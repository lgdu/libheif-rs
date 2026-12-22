#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Diagnose HEIC 4:4:4 differences on synthetic pictures, outside the benchmark.

The per-plane columns compare FFmpeg's HEVC decoder to libheif/libde265 on
the same reference stream. Exit 1 for any disagreement, 2 for setup or I/O errors.
The original 32-case diagnostic remains the default. Use --sweep to check
all 101 quality settings at 8, 10 and 12 bits, including adjacent settings.
"""
import argparse
from contextlib import nullcontext
import csv
from pathlib import Path
import sys
from tempfile import TemporaryFile
from types import SimpleNamespace

import fidelity
import run


ENCODE, DECODE = "heic-encode", "heic-decode"


def versions(warnings):
    info = dict(line.split("\t", 1) for line in run.invoke(["info"], warnings).splitlines())
    # Encode and decode may use different color kernels. Check both native
    # library versions against their own Rust workers.
    run.check_rust_workers(SimpleNamespace(case=[DECODE], warnings=warnings), info.copy())
    run.check_rust_workers(SimpleNamespace(case=[ENCODE], warnings=warnings), info)
    return {"libheif": info["libheif"], "x265": info["x265_runtime"],
            "libde265": info["libde265_runtime"], "ffmpeg": info["ffmpeg"]}


def differences(reference, independent, size, fmt):
    import numpy as np

    depth, layout = fidelity.NATIVE_LAYOUT[fmt]
    expected = run.PLANE_HEADER.pack(1, 13, 6, 1, depth, layout)
    if not reference.startswith(expected):
        raise RuntimeError("unexpected reference NCLX, bit depth or chroma")
    original = reference[len(expected):]
    if len(original) != fidelity.raw_size(size, fmt) or len(independent) != len(original):
        raise RuntimeError("wrong number of visible 4:4:4 samples")
    dtype = "<u2" if depth > 8 else "u1"
    # Widen before subtraction to preserve negative and low-bit differences.
    delta = np.abs(np.frombuffer(original, dtype=dtype).astype(np.int32) -
                   np.frombuffer(independent, dtype=dtype).astype(np.int32))
    result = {"ffmpeg_identical": not delta.any()}
    for name, values in zip("yuv", delta.reshape(3, -1), strict=True):
        result[name + "_max_abs"] = int(values.max())
        result[name + "_mismatch_pixels"] = int(np.count_nonzero(values))
    return result


def check(args, size):
    with TemporaryFile() as raw, TemporaryFile() as ref, TemporaryFile() as rust, \
            TemporaryFile() as original, TemporaryFile() as decoded, TemporaryFile() as independent:
        fidelity.planar_pattern(raw, size, args.pattern, args.input_format)
        run.once(args, ENCODE, raw, size, ref)
        run.rust_once(args, ENCODE, raw, size, "time", rust)
        ref.seek(0)
        rust.seek(0)
        files_identical = ref.read() == rust.read()

        run.once(args, DECODE, ref, size, original, "verify-native")
        run.rust_once(args, DECODE, rust, size, "verify-native", decoded)
        fidelity.independent_decode(run.once, args, ENCODE, ref, size, independent)
        original.seek(0)
        decoded.seek(0)
        independent.seek(0)
        reference = original.read()
        return {"width": size[0], "height": size[1], "pattern": args.pattern,
                "input_format": args.input_format, "quality": args.quality,
                "files_identical": files_identical, "native_identical": decoded.read() == reference,
                **differences(reference, independent.read(), size, args.input_format)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="new CSV file (default stdout)")
    parser.add_argument("--sweep", action="store_true", help="test Q0–100 at all three bit depths")
    options = parser.parse_args()
    output = options.output
    formats = ("yuv444p", "yuv444p10le", "yuv444p12le") if options.sweep else ("yuv444p", "yuv444p10le")
    qualities = range(101) if options.sweep else (0, 10, 20, 80)
    warnings = set()
    info = versions(warnings)
    failed = 0
    with (output.open("x", newline="", encoding="utf-8") if output else nullcontext(sys.stdout)) as stream:
        writer = None
        for size in ((5, 3), (129, 97)):
            for pattern in ("gradient", "noise"):
                for fmt in formats:
                    for quality in qualities:
                        args = SimpleNamespace(threads=1, quality=quality, pattern=pattern,
                                               input_format=fmt, lossless=False, warnings=warnings)
                        row = {**check(args, size), **info}
                        if writer is None:
                            writer = csv.DictWriter(stream, fieldnames=list(row), lineterminator="\n")
                            writer.writeheader()
                        writer.writerow(row)
                        if not (row["files_identical"] and row["native_identical"] and row["ffmpeg_identical"]):
                            failed += 1
    if failed:
        print(f"{failed} HEIC 4:4:4 cases differ. See CSV for per-plane errors.", file=sys.stderr)
    return int(bool(failed))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError) as error:
        print(f"HEIC 4:4:4 diagnostic failed: {error}", file=sys.stderr)
        sys.exit(2)
