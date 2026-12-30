#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare local edits against original samples and libheif 1.23.7 on Linux."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path
import sys
import tempfile

from p182_grid import client, invoke, require


def expected(tiled, depth, alpha, edited):
    # P18.2 uses lossless 4:4:4 and an independent monochrome coverage image.
    # Grid reads display the visible rectangle; tili reads return full packets.
    pixels = bytearray(b"123,119,1,1\n")
    for pos in ([3, 0, 2, 1, 3] if tiled else [0]):
        w, h = (64, 64) if tiled else (123, 119)
        for channel in (0, 1, 2, 6):
            mask = channel == 6
            bits = alpha if mask else depth
            pixels.extend(f"{channel},{w},{h},{bits}\n".encode())
            for row in range(h):
                for col in range(w):
                    x, y = col + 64 * (pos % 2), row + 64 * (pos // 2)
                    if edited and x >= 64 and y >= 64:
                        # Top right colour and bottom left alpha donors.
                        if mask:
                            x -= 64
                        else:
                            y -= 64
                    x, y = min(x, 122), min(y, 118)
                    if mask:
                        code = (x * 23 + y * 11) % (1 << bits)
                    else:
                        code = ((x * 9 + y * 3 + channel * 55) % 256) << (bits - 8)
                    pixels.extend(code.to_bytes(1 if bits == 8 else 2, sys.byteorder))
    return pixels


def compare(args, work):
    rust = args.rust.resolve(strict=True)
    ref = (args.prefix / "lib/libheif.so.1").resolve(strict=True)
    experiment = None
    if args.experimental:
        experiment = (args.experimental / "lib/libheif.so.1").resolve(strict=True)
        require(b"heif_context_add_tiled_image" in invoke(["nm", "-D", "--defined-only", experiment]),
                "experimental libheif 1.23.7 required")
    libs = [ref] + ([experiment] if experiment else [])
    require(not any(rust.samefile(lib) for lib in libs), "separate Rust and reference required")
    exe = client(work / "read", "p182_grid.cc", args.prefix, [rust, *libs])
    for layout in ("grid", "tili"):
        tiled = layout == "tili"
        upstream = experiment if tiled else ref
        for depth, alpha in ((8, 10), (10, 12), (12, 10)):
            before = expected(tiled, depth, alpha, False)
            after = expected(tiled, depth, alpha, True)
            require(before != after, "empty edit")
            for codec in ("avif", "heic"):
                name = f"{layout}-{depth}-{alpha}.{codec}"
                original = args.samples / name
                updated = work / name
                invoke([args.editor, original, updated])
                for path, oracle in ((original, before), (updated, after)):
                    for provider in (rust, upstream):
                        if provider is None:
                            continue
                        for threads in ("1", "4"):
                            actual = invoke([exe, layout, path, "0", "0", "0", "0", threads, "0"],
                                            provider)
                            require(actual == oracle, f"{name} {path} {provider} {threads}: pixel mismatch")
                yield (name, "1,1", "1,0", "0,1", 6, "same",
                       "same" if upstream else "experimental_required",
                       sha256(before).hexdigest(), sha256(after).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("prefix", "rust", "samples", "editor", "output", "experimental"):
        parser.add_argument("--" + flag, required=flag != "experimental", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(compare(args, Path(tmp)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(("file", "tile", "colour_source", "alpha_source", "unchanged_packets",
                         "rust_planes", "libheif_planes", "original_sha256", "edited_sha256"))
        writer.writerows(rows)
