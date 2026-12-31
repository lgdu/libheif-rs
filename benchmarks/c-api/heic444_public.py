#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the public 4:4:4 cases across two wrappers and two libde265 providers."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory

from author import run
from compare import LIB, ROOT, TARGET, cases, require
from planes import MODES, parse
from rs_decoder_compare import check_decoder


def fixtures(args):
    # Choose by decoded planes. Five of the eight prefer RGB in the header.
    with (ROOT / "docs/c-planes.csv").open(newline="") as f:
        selected = {(r["source"], r["path"]) for r in csv.DictReader(f)
                    if r["set"] == "HEIC" and r["original_native"].startswith("0/3 ")}
    require(len(selected) == 8, "review the public HEIC 4:4:4 inventory")
    for kind, source, name, path, checksum in cases(args):
        if kind == "HEIC" and (source, name) in selected:
            selected.remove((source, name))
            require(sha256(path.read_bytes()).hexdigest() == checksum, "fixture digest changed")
            yield path
    require(not selected, "missing public HEIC 4:4:4 input")


def provider(args, directory, label, wrapper, decoder):
    folder = directory / label
    folder.mkdir()
    lib = folder / "libheif.so.1"
    lib.symlink_to(wrapper.resolve(strict=True))
    (folder / "libde265.so.0").symlink_to(decoder.resolve(strict=True))
    check_decoder(args, lib, decoder)
    return lib


def compare(args, directory):
    require(not args.original.samefile(args.rust), "expected two distinct libheif providers")
    require(not args.de265.samefile(args.de265_rs), "expected two distinct libde265 providers")
    reference = provider(args, directory, "reference", args.original, args.de265)
    same = provider(args, directory, "same", args.rust, args.de265)
    alternate = provider(args, directory, "alternate", args.rust, args.de265_rs)
    results = []
    images = list(fixtures(args))
    for mode in MODES:
        request = "444" if mode == "explicit" else mode
        counts = Counter()
        for path in images:
            ref, common, other = (parse(run(args.work / "client", lib, path, "borrow", request).decode().strip())
                                  for lib in (reference, same, alternate))
            require(ref.ok and common.ok and other.ok, f"{request} decode failed")
            if request == "native":
                require(ref.layout.startswith("0/3 ") and {"Y", "Cb", "Cr"} <= ref.planes.keys(),
                        "expected YCbCr 4:4:4")
            # Change just libheif, just libde265, and finally both.
            counts["wrapper"] += ref == common
            counts["decoder"] += common == other
            counts["total"] += ref == other
        results.append([request, len(images), counts["wrapper"], counts["decoder"], counts["total"]])
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=TARGET / "c-api", help="clients from check.sh")
    parser.add_argument("--heic", type=Path, default=TARGET / "heic-public/data")
    parser.set_defaults(avif=TARGET / "avif-iso/official")  # cases() enumerates both manifests.
    parser.add_argument("--original", type=Path, default=LIB / "install/lib/libheif.so.1")
    parser.add_argument("--rust", type=Path, help="defaults to the Rust library from check.sh")
    parser.add_argument("--de265", type=Path, required=True, help="reference libde265.so.0")
    parser.add_argument("--de265-rs", type=Path, required=True, help="libde265-rs libde265.so.0")
    parser.add_argument("--report", type=Path, required=True, help="aggregate CSV output path")
    args = parser.parse_args()
    args.rust = args.rust or args.work / "rust/libheif.so.1"
    with TemporaryDirectory(dir=args.work) as tmp:
        rows = compare(args, Path(tmp).resolve())
    with args.report.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["request", "files", "wrapper_exact", "decoder_exact", "end_to_end_exact"])
        writer.writerows(rows)
    require(all(n == a == b == c for _, n, a, b, c in rows), "public HEIC 4:4:4 output changed")


if __name__ == "__main__":
    main()
