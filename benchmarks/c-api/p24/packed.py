#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare uncompressed bit packing against a plane formula, FFmpeg and the original C ABI."""
from collections import Counter
from hashlib import sha256
import os
from pathlib import Path
import subprocess

from common import LIBS, OK, WORK, check, one, run
from panels import save

# Rawvideo accepts packed YUV but needs a 32-bit demuxer stride for v410.
FFMPEG = {
    "2vuy": ("uyvy422", "yuv422p"),
    "yuv2": ("yuyv422", "yuv422p"),
    "yvyu": ("yvyu422", "yuv422p"),
    "y210": ("y210le", "yuv422p10le"),
    "v210": ("v210", "yuv422p10le"),
    "v410": ("v410", "yuv444p10le"),
}


def ffmpeg(name, key):
    fmt, planar = FFMPEG[name]
    args = ["-f", "rawvideo", "-pixel_format", fmt]
    if fmt == "v210":
        args = ["-f", "v210"]
    if fmt == "v410":
        args = ["-f", "rawvideo", "-pixel_format", "rgba", "-c:v", "v410"]
    return subprocess.check_output(
        ["ffmpeg", "-nostdin", "-loglevel", "error", *args, "-video_size", "48x8", "-i",
         key + ".bin", "-frames:v", "1", "-pix_fmt", planar, "-threads", "1", "-f", "rawvideo", "-"],
        cwd=WORK, timeout=20,
    )


def reference(name):
    if name.startswith(("mono", "one")):
        bits, factors = int(name[-2:]), [(0, 1)]
    elif name.startswith("rgb"):
        bits, factors = int(name[3:]), [(4, 1), (5, 1), (6, 1)]
    else:
        bits = 10 if name in ("y210", "v210", "v410") else 8
        sub = {"yuv1": 4, "v410": 1}.get(name, 2)
        factors = [(1, 1), (2, sub), (3, sub)]
    return b"".join(
        ((i * 73 + kind * 297 + 3) % (1 << bits)).to_bytes((bits + 7) // 8, "little")
        for kind, divisor in factors for i in range(48 * 8 // divisor)
    )


def decode(side, key, expected):
    out = WORK / "planes.bin"
    out.unlink(missing_ok=True)
    row = one(side, "probe", key + ".heif", "decode", 0, 0, 0, 99, 99, out)
    code = row[5] if len(row) > 5 else row[-1]
    if code == OK:
        check(len(row) == 9 and row[7] == "", side, key, row)
        equal = out.read_bytes() == expected
        check(equal or side == "upstream", side, key, row)
        return "exact" if equal else "different"
    check(side == "upstream" and not out.exists(), side, key, row)
    return code


def main():
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    rows = []
    for line in run("./packed"):
        name, mode, version = line.split(",")
        check(int(version) == int(mode == "short"), name, mode, version)
        pixels = reference(name)
        key = "packed-" + name + "-" + mode
        compared = ""
        if name in FFMPEG and mode in ("short", "long"):
            actual = ffmpeg(name, key)
            check(actual == pixels, key, actual[:20], pixels[:20])
            compared = "exact"
        a, b = [decode(side, key, pixels) for side in LIBS]
        expected = "4/3001" if mode == "short" else "exact" if name == "one10" else "4/3002"
        check(a == expected and b == "exact", key, a, b, expected)
        rows.append((name, mode, version, a, b, compared, sha256(pixels).hexdigest()))
    check(len(rows) == 78 and sum(bool(r[5]) for r in rows) == 12, len(rows))
    print("uncompressed upstream", Counter(r[3] for r in rows))
    save("packed", "layout storage version upstream rust ffmpeg planes_sha256", rows)


if __name__ == "__main__":
    main()
