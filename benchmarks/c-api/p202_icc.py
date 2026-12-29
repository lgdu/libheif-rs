#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare ICC associations, Alpha and visible RGBA on nested overlays."""
import argparse
import csv
import hashlib
import os
import subprocess
import tempfile
from pathlib import Path

from p182_grid import client, invoke, require


def compare(args, work):
    ref = (args.prefix / "lib/libheif.so.1").resolve(strict=True)
    rust = args.rust.resolve(strict=True)
    require(not ref.samefile(rust), "independent providers required")
    exe = client(work / "reader", "p202_icc.c", args.prefix, [ref, rust])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "p202_nested_icc"], check=True,
                       env=dict(os.environ, HEIF_P20_ICC_OUTPUT=str(work)))
    samples = args.samples or work
    for ext in ("avif", "heic"):
        profiles = [samples / f"{ext}-{i}.icc" for i in range(1, 5)]
        cmd = [exe, samples / f"nested.{ext}", *profiles]
        raw = invoke(cmd, ref)
        require(raw == invoke(cmd, rust), f"{ext} RGBA mismatch")
        for i, (kind, profile) in enumerate(zip(("iovl", "iovl", "coded", "iden"), profiles), 1):
            w, h = (67, 66) if i == 1 else (64, 64)
            pixels, raw = raw[:4 * w * h], raw[4 * w * h:]
            require(len(pixels) == 4 * w * h, f"truncated {ext} item {i}")
            yield (ext, i, kind, w, h, int(i >= 3), int(i == 3),
                   hashlib.sha256(profile.read_bytes()).hexdigest(), hashlib.sha256(pixels).hexdigest())
        require(not raw, "unexpected trailing pixels")


def main():
    parser = argparse.ArgumentParser()
    for arg in ("prefix", "rust", "output", "samples"):
        parser.add_argument("--" + arg, type=Path, required=arg != "samples")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        rows = list(compare(args, Path(work)))
    with args.output.open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(("format", "id", "kind", "width", "height", "alpha", "premultiplied",
                      "icc_sha256", "rgba_sha256"))
        out.writerows(rows)
    print(f"{len(rows)} nested overlay items match libheif (ICC, NCLX, alpha and RGBA)")


if __name__ == "__main__":
    main()
