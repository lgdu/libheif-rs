# SPDX-License-Identifier: LGPL-3.0-or-later
"""Untimed cross-decoding and reconstruction scores in native YUV, luma or RGB."""
import math
import os
import subprocess
import tempfile


DECODERS = {"avif-encode": "libaom-av1", "heic-encode": "hevc"}


# Layout identifiers match the verify-native wire header, independent of
# HEVC's chroma_format_idc values.
PLANE_FORMATS = {(8, 0): "yuv420p", (10, 0): "yuv420p10le", (12, 0): "yuv420p12le",
                 (8, 1): "yuv444p", (10, 1): "yuv444p10le", (12, 1): "yuv444p12le",
                 (8, 2): "yuv422p", (10, 2): "yuv422p10le", (12, 2): "yuv422p12le",
                 (8, 3): "gray", (10, 3): "gray10le", (12, 3): "gray12le"}
NATIVE_LAYOUT = {fmt: info for info, fmt in PLANE_FORMATS.items()}
# Wider decode fixtures must not silently extend Rust encoder acceptance.
ENCODE_FORMATS = tuple(fmt for fmt, (depth, _) in NATIVE_LAYOUT.items() if depth in (8, 10, 12))


def plane_sizes(size, fmt):
    """Visible rows and samples. Only 4:2:0 subsamples chroma vertically."""
    _, layout = NATIVE_LAYOUT[fmt]
    if layout == 3:
        return (size,)
    w, h = size
    chroma = (w if layout == 1 else (w+1)//2, (h+1)//2 if layout == 0 else h)
    return size, chroma, chroma


def raw_size(size, fmt):
    depth, _ = NATIVE_LAYOUT[fmt]
    return sum(w*h for w, h in plane_sizes(size, fmt)) * (2 if depth > 8 else 1)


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
    """Deterministic full-range native samples, including the low bits."""
    import numpy as np
    if fmt not in NATIVE_LAYOUT or kind not in ("gradient", "noise"):
        raise ValueError("unsupported planar pattern")
    depth = NATIVE_LAYOUT[fmt][0]
    peak = (1 << depth) - 1
    dtype = "<u2" if depth > 8 else "u1"
    rng = np.random.default_rng(42)
    for plane, (width, height) in enumerate(plane_sizes(size, fmt)):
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


def alpha_pattern(dest, size, kind, fmt):
    """Append an independent, full-resolution coverage plane, including low bits."""
    import numpy as np
    planar_pattern(dest, size, kind, fmt)
    w, h = size
    depth = NATIVE_LAYOUT[fmt][0]
    maximum = (1 << depth) - 1
    rng = np.random.default_rng(43)
    x = np.arange(w, dtype=np.int64)
    for y in range(h):
        if kind == "noise":
            values = rng.integers(0, maximum+1, size=w)
        else:
            values = np.clip((3*x+y)*maximum//max(1, w+h//3) - maximum, 0, maximum)
        dest.write(values.astype("<u2" if depth > 8 else "u1").tobytes())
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


def metrics(source, decoded, size, fmt="rgb24", *, with_alpha=False):
    """Weight each native sample equally. For RGB, average over the channels."""
    w, h = size
    source.seek(0)
    decoded.seek(0)
    if fmt in ("rgb24", "rgba"):
        peak, planes = 255, [(w, h, 3 if fmt == "rgb24" else 4)]
    else:
        peak = (1 << NATIVE_LAYOUT[fmt][0]) - 1
        planes = [(pw, ph, 1) for pw, ph in plane_sizes(size, fmt)]
    if with_alpha:
        planes.append((w, h, 1))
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
    return scores_dict(peak, count, squared_error, max_error, scores, fmt)


def scores_dict(peak, count, squared_error, max_error, scores, fmt):
    return {"psnr_db": 10*math.log10(peak**2*count/squared_error) if squared_error else None,
            "squared_error": squared_error, "ssim": scores/count, "max_abs_error": max_error,
            "exact": squared_error == 0, "pixel_format": fmt}


def alpha_metrics(source, decoded, size, fmt):
    """Preserve independent color and coverage metrics in addition to the total."""
    result = metrics(source, decoded, size, fmt, with_alpha=True)
    source.seek(0)
    decoded.seek(0)
    peak = (1 << NATIVE_LAYOUT[fmt][0])-1
    err = maximum = count = 0
    total = 0.0
    for w, h in plane_sizes(size, fmt):
        sq, worst, ssim = _score_plane(source, decoded, w, h, 1, peak)
        err += sq
        maximum = max(maximum, worst)
        total += ssim
        count += w*h
    result["color"] = scores_dict(peak, count, err, maximum, total, fmt)
    result["alpha"] = scores_dict(peak, size[0]*size[1],
                                  *_score_plane(source, decoded, *size, 1, peak), "alpha")
    return result


def rgba_metrics(source, decoded, size):
    """Keep separate alpha scores so opaque pixels cannot hide coverage errors."""
    result = metrics(source, decoded, size, "rgba")
    with tempfile.TemporaryFile() as rgb, tempfile.TemporaryFile() as alpha, \
            tempfile.TemporaryFile() as colors, tempfile.TemporaryFile() as masks:
        for packed, color, mask in ((source, rgb, alpha), (decoded, colors, masks)):
            packed.seek(0)
            while chunk := packed.read(256*1024):
                samples = bytearray(chunk)
                mask.write(samples[3::4])
                del samples[3::4]
                color.write(samples)
        result["rgb"] = metrics(rgb, colors, size)
        result["alpha"] = metrics(alpha, masks, size, "gray")
    return result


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
    depth, layout = (8, int(identity)) if fmt == "rgb24" else NATIVE_LAYOUT[fmt]
    expected = bytes([0, 1, 0, 13, 0, 0 if identity else 6, 1, depth, layout])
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
