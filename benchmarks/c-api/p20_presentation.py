#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check rendition order and independent display properties through three readers."""
import argparse
import csv
import io
import os
from pathlib import Path
import subprocess
import tempfile

from p162_layers import HERE
from p182_grid import client, invoke, require

VARIANTS = ("flat-base", "flat-alternate", "grid-base", "grid-alternate",
            "covered-base", "covered-alternate", "pq", "hlg")
ICC = "328 de74a081b70f1879"
EMPTY = "0 cbf29ce484222325"
CLLI = "1065 311"
MDCV = "8500 39850 6550 2300 35400 14600 15635 16450 10000000 50"


def properties(metadata, avif, path, providers):
    reverse = path.stem in ("pq", "hlg")
    first = int(not path.stem.endswith("-base"))
    covered = int(path.stem.startswith("covered-"))
    base, tone = (EMPTY, ICC) if reverse else (ICC, EMPTY)
    base_light, tone_light = (CLLI, "0 0") if reverse else ("0 0", CLLI)
    spec = f"1 1 1 2 0 0 {base} {CLLI} {MDCV}" if reverse else f"2 0 0 1 1 1 {base}"
    ref, rust = (invoke([metadata, path], provider) for provider in providers)
    require(ref == rust, f"{path} differing altr, ICC or static metadata")
    primary, derived, rest = ref.decode().strip().split(" ", 2)
    require(int(primary) > 0 and int(derived) > 0 and primary != derived and
            rest == f"{first} {spec}", f"{path} unexpected properties {ref}")
    selection = ""
    if path.suffix == ".avif":
        # libavif honours the first supported entity in altr. With a primary
        # preference no gain image should be returned, even with CONTENT_ALL.
        desc = f"132 130 {10 if reverse else 8} {covered} {covered} {base} {base_light}"
        if first:
            desc += f" 66 65 {tone} {tone_light}"
        decoded = invoke([avif, path]).decode().strip()
        require(decoded == desc, f"{path} expected {desc}, got {decoded}")
        selection = "base+gain" if first else "base"
    return (primary, derived, "alternate" if first else "base", "alternate" if reverse else "base",
            "base" if reverse else "alternate", selection)


def compare(args, work):
    providers = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not providers[0].samefile(providers[1]), "independent providers required")
    metadata = client(work / "metadata", "p20_presentation.c", args.prefix, providers)
    digest = client(work / "digest", "p162_gain.c", args.prefix, providers)
    avif = work / "avif"
    invoke(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-DUSE_AVIF",
            "-I", args.avif / "source/include", HERE / "p20_presentation.c",
            args.avif / "build/libavif.a", "-ldav1d", "-pthread", "-lm", "-o", avif])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "gain::tests::presentation"], check=True,
                       env=dict(os.environ, HEIF_P20_PRESENTATION_OUTPUT=str(work)))
    files = [(args.samples or work) / f"{label}.{ext}"
             for ext in ("avif", "heic") for label in VARIANTS]
    ref, rust = (invoke([digest, *files], provider) for provider in providers)
    require(ref == rust, "decoded base or gain differs from libheif")
    pixels = csv.DictReader(io.StringIO(ref.decode()))
    seen = {}
    for path, row in zip(files, pixels, strict=True):
        require(row["file"] == str(path) and row["base_size"] == "132x130" and
                row["gain_size"] == "66x65" and row["base_bits"] == row["gain_bits"] == "10", row)
        checksums = row["base_fnv64"], row["gain_fnv64"]
        kind = path.stem.split("-")[0]
        require(seen.setdefault(kind, checksums) == checksums, f"{path} lossless pixels changed")
        yield (path.name, *properties(metadata, avif, path, providers), *checksums)


def main():
    parser = argparse.ArgumentParser()
    for arg in ("prefix", "rust", "output", "samples", "avif"):
        parser.add_argument("--" + arg, type=Path, required=arg != "samples")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        rows = list(compare(args, Path(folder)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(("file", "primary_id", "tone_id", "preferred", "icc", "clli_mdcv",
                         "strict_libavif", "base_rgba10_fnv64", "gain_rgba10_fnv64"))
        writer.writerows(rows)
    print(f"{len(rows)} ISO pairs match libheif, 8 AVIF rendition selections match libavif")


if __name__ == "__main__":
    main()
