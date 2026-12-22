#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check packed RGB(A) bytes on small synthetic pictures without running a benchmark."""

import argparse
from contextlib import nullcontext
import csv
from pathlib import Path
import sys
from tempfile import TemporaryDirectory, TemporaryFile
from types import SimpleNamespace

import p6
import run


def validate(data, size, pixels, depth):
    """Check the significant bits and opaque alpha, and normalize to little endian."""
    step = run.WIDE_RGB[pixels]
    if len(data) != size[0]*size[1]*step:
        raise RuntimeError("wrong wide RGB output size")
    if pixels.endswith("-be"):
        swapped = bytearray(len(data))
        swapped[::2], swapped[1::2] = data[1::2], data[::2]
        data = bytes(swapped)
    maximum = (1 << depth) - 1
    if max(data[1::2]) > maximum >> 8:
        raise RuntimeError("sample exceeds the output bit depth")
    if step == 8 and (min(data[6::8]) != 255 or min(data[7::8]) != maximum >> 8):
        raise RuntimeError("expected opaque alpha")
    return data


def check(source, case, args, size, fmt, pattern):
    expected = [1, 1, 1, 0] if pattern == "limited" else [1, 13, 6, 1]
    info = run.verify_planes(args, case, source, size)
    if info["format"] != fmt or info["nclx"] != expected:
        raise RuntimeError(f"unexpected synthetic input for {case} {fmt} {pattern}")
    with TemporaryFile() as rgb, TemporaryFile() as rust:
        run.once(args, case, source, size, rgb)
        run.rust_once(args, case, source, size, "verify-rgb", rust)
        run.require_same(rgb, rust, f"{case} {fmt} {pattern} RGB8")
    depth = max(10, info["bit_depth"])
    previous = {}
    for pixels in run.WIDE_RGB:
        options = SimpleNamespace(**vars(args), wide_rgb=pixels)
        label = f"{case} {fmt} {pattern} {pixels}"
        with TemporaryFile() as reference:
            run.once(options, case, source, size, reference, pixels)
            for mode in run.CORE:
                with TemporaryFile() as rust:
                    run.rust_once(options, case, source, size, mode, rust)
                    run.require_same(reference, rust, f"{label} {mode}")
            reference.seek(0)
            data = validate(reference.read(), size, pixels, depth)
        if previous.setdefault(pixels.split("-")[0], data) != data:
            raise RuntimeError(f"{label}: byte orders disagree")
        yield {"case": case, "format": fmt, "width": size[0], "height": size[1],
               "pattern": pattern, "pixels": pixels, "output_bit_depth": depth,
               "output_bytes": len(data), "identical": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="new CSV file (default stdout)")
    output = parser.parse_args().output
    args = SimpleNamespace(case=list(run.RUST_DECODERS), threads=1, quality=80,
                           warnings=set(), pattern="gradient")
    versions = dict(line.split("\t", 1) for line in run.invoke(["info"], args.warnings).splitlines())
    run.check_rust_workers(args, versions)
    size = (65, 67)
    with (output.open("x", newline="", encoding="utf-8") if output else nullcontext(sys.stdout)) as stream:
        writer = None
        for case in args.case:
            codec = case.split("-")[0]
            generate = p6.heic if codec == "heic" else p6.avif
            for fmt in run.PLANE_FORMATS.values():
                for pattern in ("gradient", "limited", "noise"):
                    with TemporaryDirectory() as directory:
                        path = Path(directory) / f"synthetic.{codec}"
                        generate(path, fmt, *size, pattern)
                        with path.open("rb") as source:
                            for row in check(source, case, args, size, fmt, pattern):
                                if writer is None:
                                    writer = csv.DictWriter(stream, fieldnames=list(row), lineterminator="\n")
                                    writer.writeheader()
                                writer.writerow(row)


if __name__ == "__main__":
    main()
