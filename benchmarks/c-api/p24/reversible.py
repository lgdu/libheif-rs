#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare raw integer reconstruction and report decoder-specific phase handling."""
from collections import Counter
from hashlib import sha256
from pathlib import Path
import os
import subprocess

from common import WORK, check, run
from panels import save


def original(key, kind, plugin, source, fmt):
    root = Path(os.environ["AVC_WORK" if kind == "x264" else "J2K_WORK"])
    env = dict(os.environ, LD_LIBRARY_PATH=str(root / "oracle/libheif") + ":" + os.environ["LD_LIBRARY_PATH"])
    p = subprocess.run(["./read", key + ".heif", plugin, "raw"], cwd=WORK,
                       env=env, capture_output=True, timeout=20)
    if p.returncode:
        check(p.returncode == 1 and not p.stdout, key, plugin, p.stderr[-150:])
        return p.stderr.decode().strip().splitlines()[-1]
    if p.stdout == source:
        return "exact"
    if kind == "x264" and fmt.startswith("I400"):
        # The original FFmpeg plugin can add neutral 4:2:0 chroma to grey.
        depth = int(fmt.partition("p")[2] or 8)
        fill = (1 << (depth - 1)).to_bytes((depth + 7) // 8, "little")
        check(p.stdout == source + fill * 2048, key, p.stdout[len(source):][:12])
        return "extra-neutral-chroma"
    return "different"


def phased(fmt, x, y, key):
    depth = int(fmt.partition("p")[2] or 8)
    factors = [(1, 1)]
    if not fmt.startswith("I400"):
        factors += [{"420": (2, 2), "422": (2, 1), "444": (1, 1)}[fmt[1:4]]] * 2
    def ceil(n, d):
        return (n + d - 1) // d
    shapes = []
    samples = 0
    for dx, dy in factors:
        x0, y0 = ceil(x, dx), ceil(y, dy)
        w, h = ceil(x + 137, dx) - x0, ceil(y + 111, dy) - y0
        shapes.append(f"{x0}+{y0}:{w}x{h}.{depth}")
        samples += w * h
    expected = b"".join(
        ((i * 1879 + i // 73 * 571 + 97) % (1 << depth)).to_bytes((depth + 7) // 8, "little")
        for i in range(samples)
    )
    item = key + ".j2k"
    raw = subprocess.run(["./levels", item, "0"], cwd=WORK, timeout=20, capture_output=True, check=True)
    check(raw.stderr.decode().split() == [",".join(shapes), "0", "0"], key, shapes, raw.stderr)
    independent = subprocess.check_output(["./openjpeg", "layers", item, "1", "0"], cwd=WORK, timeout=20)
    check(expected == (WORK / (key + ".raw")).read_bytes() == raw.stdout == independent, key)
    return expected


def main():
    rows = []
    for line in run("./lossless", "--wavelet", timeout=120):
        key, kind, fmt, x, y, native = line.split(",")
        a = b = ""
        if kind == "OpenJPH":
            data = phased(fmt, int(x), int(y), key)
            a = b = "exact"
        else:
            data = (WORK / (key + ".raw")).read_bytes()
        jpeg = "" if kind == "x264" else original(key, kind, "openjpeg", data, fmt)
        ffmpeg = original(key, kind, "ffmpeg", data, fmt)
        check(kind == "OpenJPH" or (jpeg or ffmpeg) in ("exact", "extra-neutral-chroma"), key, jpeg, ffmpeg)
        rows.append((kind, fmt, x, y, len(data), sha256(data).hexdigest(), "exact", a, b, native, jpeg, ffmpeg))
    check(len(rows) == 72, len(rows))
    ht = [r for r in rows if r[0] == "OpenJPH"]
    check(len(ht) == 48, len(ht))
    for r in ht:
        check((r[-3] == "phased") == (r[-2] == "decode 7/0"), r)
        check(r[-2] in ("exact", "decode 7/0"), r)
        if r[-3] == "exact":
            check(r[-1] == "exact", r)
        elif r[-3] == "unverified":
            check(r[-1] == "different", r)
    for col, label in [(-3, "Rust/FFmpeg"), (-2, "libheif/OpenJPEG"), (-1, "libheif/FFmpeg")]:
        print("HTJ2K", label, Counter(r[col] for r in ht))
    save("reversible", "encoder format x y bytes source_sha256 rust independent_openjph "
         "independent_openjpeg native_control upstream_openjpeg upstream_ffmpeg", rows)


if __name__ == "__main__":
    main()
