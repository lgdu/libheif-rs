#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read lossless AVIF tail tiles without changing brands, flags or descriptors."""
import argparse
import csv
import hashlib
import os
import subprocess
import tempfile
from pathlib import Path

from p182_grid import HERE, client, invoke, require


def expected(w, h, sampling, bits, prem):
    raw = bytearray(f"{w},{h},1,{prem}\n".encode())
    mask = (1 << bits) - 1
    index = 0
    for plane in (0, 1, 2, 6):
        uv = plane in (1, 2)
        width = w // 2 if uv and sampling in (420, 422) else w
        height = h // 2 if uv and sampling == 420 else h
        raw.extend(f"{plane},{width},{height},{bits}\n".encode())
        if plane == 6:
            index = 0
        for i in range(index, index + width * height):
            value = (i * 317 + 71 if plane == 6 else i * 103 + 37) & mask
            raw.extend(value.to_bytes(1 if bits == 8 else 2, "little"))
        index += width * height
    return raw


def compare(args, work):
    ref = (args.prefix / "lib/libheif.so.1").resolve(strict=True)
    rust = args.rust.resolve(strict=True)
    require(not ref.samefile(rust), "independent providers required")
    grid = client(work / "grid", "p182_grid.cc", args.prefix, [ref, rust])
    avif = work / "avif"
    invoke(["cc", "-Wall", "-Wextra", "-Werror", "-I", args.avif / "source/include",
            HERE / "p192_avif.c", args.avif / "build/libavif.a", "-ldav1d",
            "-pthread", "-lm", "-o", avif])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "--features", "encode",
                        "--lib", "p202_strict_transparent", "--", "--ignored"], check=True,
                       env=dict(os.environ, HEIF_P20_GRID_OUTPUT=str(work)))
    cases = args.samples or work
    for sampling, sub, sizes in ((420, 1, [(66, 66), (126, 122)]),
                                 (422, 2, [(66, 65), (126, 121)]),
                                 (444, 0, [(65, 65), (125, 121)])):
        for bits in (8, 10, 12):
            for w, h in sizes:
                for prem in (0, 1):
                    file = cases / f"grid-{sampling}-{bits}-{w}x{h}-{prem}.avif"
                    packet = file.read_bytes()
                    require(packet[4:12] == b"ftypavif", f"{file}: major brand {packet[8:12]}")
                    oracle = expected(w, h, sampling, bits, prem)
                    readers = [("libavif", invoke([avif, file, "--pixels"]))]
                    for label, provider in (("libheif", ref), ("Rust", rust)):
                        for threads in (1, 4):
                            data = invoke([grid, "grid", file, "0", "0", "0", "0",
                                           str(threads), str(sub)], provider)
                            readers.append((f"{label}-{threads}", data))
                    for label, got in readers:
                        if got != oracle:
                            index = next((i for i, pair in enumerate(zip(got, oracle))
                                          if pair[0] != pair[1]), min(len(got), len(oracle)))
                            raise ValueError(f"{file.name} {label} byte {index}: "
                                             f"{got[index:index+16]!r} vs {oracle[index:index+16]!r}")
                    yield [file.name, w - 64, h - 64, len(readers), hashlib.sha256(oracle).hexdigest()]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("prefix", "rust", "avif", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--samples", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(compare(args, Path(tmp)))
    require(len(rows) == 36, "incomplete grid matrix")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", newline="") as output:
        writer = csv.writer(output, lineterminator="\n")
        writer.writerow(["sample", "tail_width", "tail_height", "identical_reads", "visible_sha256"])
        writer.writerows(rows)
    print(f"{len(rows)} native AVIF grids, {sum(row[3] for row in rows)} identical reads")
