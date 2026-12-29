#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the displayed and stored-tile PQ profiles without interchanging oracles."""
import argparse
from array import array
import csv
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from p162_layers import HERE
from p182_grid import client, invoke, require

MODES = ("straight", "prem")
LAYOUTS = ("flat", "base", "gain", "base+gain", "alpha", "base+alpha", "gain+alpha", "all")
STOPS = (0, 1, 3)
SIZE = 128 * 128 * 8
HEADER = ("alpha", "transformed", "stops", "base_rgba10", "gain_rgba10",
          "display_rgb_max", "display_alpha_max", "stored_rgb_max", "stored_alpha_max",
          "different_renders")


def native(reader, path, mode):
    flags, data = invoke([reader, path]).split(b"\n", 1)
    require(int(flags) == int(mode == "prem") and len(data) == SIZE * len(STOPS), path)
    return [data[i:i+SIZE] for i in range(0, len(data), SIZE)]


def errors(actual, expected):
    require(len(actual) == len(expected) == SIZE, "RGBA16 size")
    if actual == expected:
        return 0, 0
    rgb = alpha = 0
    for i, (x, y) in enumerate(zip(array("H", actual), array("H", expected), strict=True)):
        if i % 4 == 3:
            alpha = max(alpha, abs(x-y))
        else:
            rgb = max(rgb, abs(x-y))
    require(alpha == 0 and rgb <= 1, f"libavif RGB16 delta {rgb}, alpha {alpha}")
    return rgb, alpha


def compare(args, work):
    require(sys.byteorder == "little", "native RGBA16 reader requires little endian")
    providers = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not providers[0].samefile(providers[1]), "independent providers required")
    digest = client(work / "digest", "p162_gain.c", args.prefix, providers)
    reader = work / "avif"
    invoke(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
            "-I", args.avif / "source/include", HERE / "p20_pq.c",
            args.avif / "build/libavif.a", "-ldav1d", "-pthread", "-lm", "-o", reader])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "--features", "encode",
                        "--test", "alpha_gain", "libavif_profile_transforms_before_yuv_scaling"],
                       check=True, env=dict(os.environ, HEIF_P20_PQ_OUTPUT=str(work)))
    src = args.samples or work
    for mode in MODES:
        files = [src / f"{mode}-{i}.avif" for i in range(len(LAYOUTS))]
        ref, rust = (invoke([digest, *files], provider) for provider in providers)
        require(ref == rust, "decoded base or gain differs from libheif")
        pixels = csv.DictReader(io.StringIO(ref.decode()))
        # The oracle for display pixels has the same transforms applied to
        # the source equations *before* encoding, with no grid properties.
        display = native(reader, files[0], mode)
        hashes = set()
        for i, (path, row) in enumerate(zip(files, pixels, strict=True)):
            require(row["file"] == str(path) and row["base_size"] == "128x128" and
                    row["gain_size"] == "96x64" and row["base_bits"] == row["gain_bits"] == "10", row)
            pair = row["base_fnv64"], row["gain_fnv64"]
            hashes.add(pair)
            require(len(hashes) == 1, "libheif display changed with tiling")
            # libavif 5fe987bb uses untransformed child rasters. Compare
            # controls with only the children's associations removed.
            direct = native(reader, path, mode) if i else display
            if i:
                control = native(reader, src / f"{mode}-{i}-stored.avif", mode)
                require(control == direct and control != display, f"{path} libavif tile handling changed")
            for j, stops in enumerate(STOPS):
                applied = (src / f"{mode}-{stops}.rgba16").read_bytes()
                stored = (src / f"{mode}-{i}-{stops}.rgba16").read_bytes() if i else applied
                yield [mode, LAYOUTS[i], stops, *pair, *errors(applied, display[j]),
                       *errors(stored, direct[j]), int(direct[j] != display[j])]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("prefix", "rust", "avif", "samples", "output"):
        parser.add_argument("--" + name, type=Path, required=name != "samples")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        rows = list(compare(args, Path(work)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(HEADER)
        writer.writerows(rows)
    print(f"{len(rows)} PQ cases. Maximum RGB16 delta {max(max(r[5], r[7]) for r in rows)}. "
          f"Alpha16 exact. {sum(r[-1] for r in rows)} distinct display and stored renderings.")
