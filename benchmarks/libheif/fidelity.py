# SPDX-License-Identifier: LGPL-3.0-or-later
"""Untimed AVIF and HEIC cross-decoding and native and RGB reconstruction measurements."""
import math
import os
import subprocess
import tempfile


DECODERS = {"avif-encode": "libaom-av1", "heic-encode": "hevc"}


def dependencies(case):
    try:
        import numpy as np
        probe = subprocess.run(["ffmpeg", "-version"], capture_output=True, text=True)
        if probe.returncode:
            raise RuntimeError("ffmpeg version check failed")
        return {"numpy": np.__version__, "ffmpeg": probe.stdout.splitlines()[0].split()[2]}
    except (ImportError, FileNotFoundError) as e:
        raise RuntimeError(f"{case} comparison requires NumPy and FFmpeg with {DECODERS[case]}") from e


def planar_pattern(dest, size, kind, fmt):
    """Deterministic full-range 4:2:0 samples, including all ten bits."""
    import numpy as np
    if fmt not in ("yuv420p", "yuv420p10le") or kind not in ("gradient", "noise"):
        raise ValueError("unsupported planar pattern")
    w, h = size
    ten = fmt == "yuv420p10le"
    peak = 1023 if ten else 255
    dtype = "<u2" if ten else "u1"
    rng = np.random.default_rng(42)
    for plane in range(3):
        width, height = (w, h) if not plane else ((w+1)//2, (h+1)//2)
        x = np.arange(width, dtype=np.int64)
        for y in range(height):
            if kind == "noise":
                row = rng.integers(0, peak+1, size=width)
            elif plane == 0:
                row = (x+y)*peak//max(1, width+height-2)
            elif plane == 1:
                row = x*peak//max(1, width-1)
            else:
                row = (peak//8) + ((x//8 + y//8) % 2)*(3*peak//4)
            dest.write(row.astype(dtype).tobytes())
    return size


def _score_plane(source, decoded, w, h, components, peak):
    """Accumulate errors and area-weighted SSIM in non-overlapping 8x8
    windows, with population moments. Read at most eight rows at a time.
    """
    import numpy as np
    dtype = np.dtype("<u2" if peak > 255 else "u1")
    starts = np.arange(0, w, 8)
    widths = np.minimum(8, w - starts)[:, None]
    c1, c2 = (0.01 * peak)**2, (0.03 * peak)**2
    squared_error = max_error = 0
    scores = 0.0

    def read_rows(f, rows):
        length = rows*w*components*dtype.itemsize
        data = f.read(length)
        if len(data) != length:
            raise RuntimeError("short reconstruction")
        return np.frombuffer(data, dtype=dtype).reshape(rows, w, components).astype(np.float64)

    def sums(x):
        return np.add.reduceat(x.sum(axis=0), starts, axis=0)

    for y in range(0, h, 8):
        rows = min(h-y, 8)
        area = widths * rows
        a, b = read_rows(source, rows), read_rows(decoded, rows)
        delta = a-b
        max_error = max(max_error, int(np.abs(delta).max()))
        squared_error += int(np.square(delta).sum())
        ma, mb = sums(a)/area, sums(b)/area
        var_a = sums(a*a)/area - ma*ma
        var_b = sums(b*b)/area - mb*mb
        cov = sums(a*b)/area - ma*mb
        score = ((2*ma*mb + c1) * (2*cov + c2) /
                 ((ma*ma + mb*mb + c1) * (var_a + var_b + c2)))
        scores += float((score*area).sum())
    return squared_error, max_error, scores


def metrics(source, decoded, size, fmt="rgb24"):
    """Weight each native sample equally. For RGB, average over the channels."""
    w, h = size
    source.seek(0)
    decoded.seek(0)
    peak = 1023 if fmt == "yuv420p10le" else 255
    chroma = ((w+1)//2, (h+1)//2, 1)
    planes = [(w, h, 3)] if fmt == "rgb24" else [(w, h, 1), chroma, chroma]
    count = sum(width*height*n for width, height, n in planes)
    squared_error = max_error = 0
    scores = 0.0
    for plane in planes:
        err, worst, score = _score_plane(source, decoded, *plane, peak)
        squared_error += err
        max_error = max(max_error, worst)
        scores += score
    if source.read(1) or decoded.read(1):
        raise RuntimeError("unexpected extra reconstruction data")
    # JSON has no infinity. A null PSNR with zero squared error denotes +inf.
    return {"psnr_db": 10*math.log10(peak**2*count/squared_error) if squared_error else None,
            "squared_error": squared_error, "ssim": scores/count, "max_abs_error": max_error,
            "exact": squared_error == 0, "pixel_format": fmt}


def annex_b(stream):
    """Rewrite the captured libheif HEVC packet in place for FFmpeg."""
    end = stream.seek(0, os.SEEK_END)
    pos = 0
    while pos < end:
        stream.seek(pos)
        length = int.from_bytes(stream.read(4), "big")
        if length < 2 or pos + 4 + length > end:
            raise RuntimeError("invalid HEVC NAL length in captured picture")
        stream.seek(pos)
        stream.write(b"\x00\x00\x00\x01")
        pos += 4 + length
    stream.seek(0)


def independent_decode(once, args, case, encoded, size, output):
    decoder = DECODERS[case]
    command = ["ffmpeg", "-nostdin", "-v", "error", "-c:v", decoder, "-threads", "1"]
    # Read/modify the same descriptor FFmpeg inherits. Read-ahead would leave
    # its kernel file offset past the first NAL even after a buffered seek(0).
    with tempfile.TemporaryFile(buffering=0) as packet:
        if case == "heic-encode":
            # HEIC demux support varies across FFmpeg releases. Use libheif's
            # actual decoder input (including VPS/SPS/PPS), then decode with
            # FFmpeg's own HEVC implementation. x265 pads the right/bottom to
            # even sizes (minimum 64). Apply the top-left clean aperture exactly.
            w, h = size
            coded = (max(64, (w + 1) & ~1), max(64, (h + 1) & ~1))
            once(args, "heic-decode", encoded, coded, packet, "capture")
            annex_b(packet)
            source = packet
            command += ["-f", "hevc", "-i", "pipe:0", "-vf", f"crop={w}:{h}:0:0:exact=1"]
        else:
            # The AVIF demuxer may seek back to mdat after probing. Use an
            # anonymous regular file without passing a user path to FFmpeg.
            encoded.seek(0)
            source = encoded
            command += ["-i", "/proc/self/fd/0"]
        command += ["-frames:v", "1", "-threads", "1", "-f", "rawvideo", "pipe:1"]
        result = subprocess.run(command, stdin=source, stdout=output, stderr=subprocess.PIPE)
        if result.returncode or result.stderr:
            raise RuntimeError(f"{case}: independent decoding failed, check FFmpeg {decoder} support")


def check(once, args, case, source, encoded, size):
    """Verify native planes with two decoders, then score in the input domain."""
    decode = case.replace("-encode", "-decode")
    fmt = getattr(args, "input_format", "rgb24")
    identity = fmt == "rgb24" and getattr(args, "lossless", False)
    depth = 10 if fmt == "yuv420p10le" else 8
    expected = bytes([0, 1, 0, 13, 0, 0 if identity else 6, 1, depth, int(identity)])
    with tempfile.TemporaryFile() as decoded, tempfile.TemporaryFile() as planes, \
            tempfile.TemporaryFile() as independent:
        once(args, decode, encoded, size, planes, "verify-native")
        independent_decode(once, args, case, encoded, size, independent)
        independent.seek(0)
        planes.seek(0)
        if planes.read(len(expected)) != expected:
            raise RuntimeError(f"{case}: unexpected NCLX, bit depth or chroma")
        while True:
            block = planes.read(1024 * 1024)
            if block != independent.read(1024 * 1024):
                raise RuntimeError(f"{case}: FFmpeg/{DECODERS[case]} disagrees with libheif planes")
            if not block:
                break
        if fmt == "rgb24":
            once(args, decode, encoded, size, decoded)
        score = metrics(source, decoded if fmt == "rgb24" else independent, size, fmt)
        if getattr(args, "lossless", False) and not score["exact"]:
            raise RuntimeError(f"{case}: lossless reconstruction differs from input")
        return {"file_bytes": os.fstat(encoded.fileno()).st_size, **score}
