#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check transparent Apple HEIC using libheif 1.23.7 and a double-precision oracle.

Build the HEVC-enabled reference with benchmarks/libheif/build.sh. The Rust test
creates synthetic pictures in a temporary directory and checks 1 vs 4 workers.
The C API supplies the gain, stored RGB and native mask, not a composited image.
"""

import argparse
from array import array
import csv
from itertools import product
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DEFAULT_PREFIX = ROOT / "target" / "libheif-bench" / "install"
DEFAULT_OUTPUT = ROOT / "target" / "alpha-oracle" / "gain-alpha-apple.csv"


def axis(p, size):
    """Half-resolution, centre-aligned samples with edge extension."""
    pos = max(0., min(size - 1., (p + 0.5) / 2 - 0.5))
    left = int(pos)
    frac = pos - left
    return [(left, 1. - frac), (min(left + 1, size - 1), frac)]


def compare(folder, width, height, rotated, depth, prem):
    def read(name):
        return (folder / name).read_bytes()

    for plane in ("rgba8", "rgba10", "gain"):
        if read(plane + ".ref") != read(plane + ".rust"):
            raise ValueError(f"{folder.name} {plane} disagrees with libheif")
    gain, rgba = read("gain.ref"), read("rgba8.ref")
    alpha = array("B" if depth == 8 else "H", read("alpha.ref"))
    hdr = array("H", read("hdr.rust"))
    mask = (1 << depth) - 1
    if len(alpha) != width * height or len(hdr) != len(alpha) * 4:
        raise ValueError("incorrect sample count")
    w, h = width // 2, height // 2
    max_error = 0
    for i, a in enumerate(alpha):
        x, y = i % width, i // width
        # The grid fixture rotates colour CW but the independent mask CCW.
        sx, sy = (223 - y, x) if rotated else (x, y)
        source = (sx * 7 + sy * 23 if depth == 8 else sx + sy * 224) & mask
        if a != source or hdr[4*i + 3] != (a * 65535 + mask // 2) // mask:
            raise ValueError(f"{folder.name} coverage mismatch at {x},{y}")
        g = sum(gain[gy*w + gx] * wx * wy
                for gx, wx in axis(x, w) for gy, wy in axis(y, h)) / 255.
        linear_gain = g / 4.5 if g < .081 else ((g + .099) / 1.099) ** (1. / .45)
        for ch in range(3):
            code = rgba[4*i + ch]
            if prem:
                code = 0 if not a else min(255, int(code * mask / a + .5))
            s = code / 255.
            linear = s / 12.92 if s <= .04045 else ((s + .055) / 1.055) ** 2.4
            expected = int(.5 + linear * (1. + 3. * linear_gain) * 65535 / 4.)
            max_error = max(max_error, abs(expected - hdr[4*i + ch]))
    if max_error > 1:
        raise ValueError(f"{folder.name} maximum HDR RGB16 error {max_error}")
    return max_error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, default=DEFAULT_PREFIX)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    args = parser.parse_args()
    if sys.byteorder != "little":
        parser.error("little-endian host required")
    prefix = args.prefix.resolve()
    env = os.environ.copy()
    paths = [str(prefix / "lib"), env.get("LD_LIBRARY_PATH", "")]
    env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, paths))
    rows = []
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        oracle = root / "apple-original"
        subprocess.run([env.get("CXX", "c++"), "-std=c++17", "-O2", "-Wall", "-Wextra",
                        "-I" + str(prefix / "include"), HERE / "apple.cc",
                        "-L" + str(prefix / "lib"), "-Wl,-rpath-link," + env["LD_LIBRARY_PATH"],
                        "-lheif", "-o", oracle], env=env, check=True)
        env["HEIF_APPLE_FIXTURE_DIR"] = str(root)
        subprocess.run(["cargo", "test", "--locked", "--offline", "-p", "heif-heic",
                        "--features", "encode", "--test", "hdr", "--", "--ignored", "--exact",
                        "alpha::export_apple_fixtures"], cwd=ROOT, env=env, check=True)
        for layout, depth, prem in product(("coded", "grid"), (8, 12), (0, 1)):
            folder = root / f"{layout}-{depth}-{prem}"
            rotated = layout == "grid"
            w, h = (160, 224) if rotated else (224, 160)
            subprocess.run([oracle, str(w), str(h), str(depth), str(prem)],
                           cwd=folder, env=env, check=True)
            error = compare(folder, w, h, rotated, depth, prem)
            rows.append([layout, w, h, depth, prem, "exact", "exact", "exact",
                         "exact", "exact", "exact", error])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["gain_layout", "width", "height", "alpha_bits", "prem",
                         "native_alpha", "gain_y8", "compat_rgba8", "compat_rgba10_le",
                         "hdr_1_vs_4", "hdr_alpha16", "hdr_rgb16_max_abs"])
        writer.writerows(rows)
    print(f"{len(rows)} Apple HEIC fixtures passed. Wrote {args.output}")


if __name__ == "__main__":
    main()
