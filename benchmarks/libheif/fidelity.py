# SPDX-License-Identifier: LGPL-3.0-or-later
"""Untimed AVIF and HEIC cross-decoding and RGB reconstruction measurements."""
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


def metrics(source, decoded, size):
    """RGB PSNR and SSIM with uniform, non-overlapping 8x8 windows.

    Use population moments and average over RGB components. Edge windows
    contain only valid samples and are weighted by their actual area.
    Work on eight rows at a time to bound the verifier's temporary space.
    """
    import numpy as np
    w, h = size
    source.seek(0)
    decoded.seek(0)
    starts = np.arange(0, w, 8)
    widths = np.minimum(8, w - starts)[:, None]
    c1, c2 = (0.01 * 255)**2, (0.03 * 255)**2
    squared_error = 0
    scores = 0.0

    def read_rows(f, rows):
        data = f.read(rows*w*3)
        if len(data) != rows*w*3:
            raise RuntimeError("short RGB8 reconstruction")
        return np.frombuffer(data, dtype=np.uint8).reshape(rows, w, 3).astype(np.float64)

    def sums(x):
        return np.add.reduceat(x.sum(axis=0), starts, axis=0)

    for y in range(0, h, 8):
        rows = min(h-y, 8)
        area = widths * rows
        a, b = read_rows(source, rows), read_rows(decoded, rows)
        squared_error += int(np.square(a-b).sum())
        ma, mb = sums(a)/area, sums(b)/area
        var_a = sums(a*a)/area - ma*ma
        var_b = sums(b*b)/area - mb*mb
        cov = sums(a*b)/area - ma*mb
        score = ((2*ma*mb + c1) * (2*cov + c2) /
                 ((ma*ma + mb*mb + c1) * (var_a + var_b + c2)))
        scores += float((score*area).sum())
    if source.read(1) or decoded.read(1):
        raise RuntimeError("unexpected extra RGB8 data")
    count = w*h*3
    # JSON has no infinity. A null PSNR with zero squared error denotes +inf.
    return {"psnr_db": 10*math.log10(255**2*count/squared_error) if squared_error else None,
            "squared_error": squared_error, "ssim": scores/count}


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
    """Decode a complete file with the reference, then cross-check I420 with FFmpeg."""
    decode = case.replace("-encode", "-decode")
    with tempfile.TemporaryFile() as decoded, tempfile.TemporaryFile() as planes, \
            tempfile.TemporaryFile() as independent:
        once(args, decode, encoded, size, decoded)
        once(args, decode, encoded, size, planes, "verify420")
        independent_decode(once, args, case, encoded, size, independent)
        independent.seek(0)
        planes.seek(0)
        if planes.read(7) != bytes([0, 1, 0, 13, 0, 6, 1]):
            raise RuntimeError("expected full-range NCLX 1/13/6")
        while True:
            block = planes.read(1024 * 1024)
            if block != independent.read(1024 * 1024):
                raise RuntimeError(f"{case}: FFmpeg/{DECODERS[case]} disagrees with libheif I420")
            if not block:
                break
        return {"file_bytes": os.fstat(encoded.fileno()).st_size, **metrics(source, decoded, size)}
