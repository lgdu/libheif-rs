#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay the 14 P20 images or the small input controls with one relocated SDK."""
import argparse
from collections import Counter
import os
from pathlib import Path
import platform
from shutil import copyfile
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from compare import ROOT, TARGET, require
from p20_dynamic import REFERENCE, execute, read, verify_rgb
from p20_dynamic_build import C11, PUBLIC, run as compile_client
from release_rgb import benchmark, public_inputs
from holdout import inputs as avif_inputs
from p13_report import LABELS
from p20_heic import extras
from perf import digest, inputs as heic_inputs


def controls(arch):
    scores = read(ROOT / "docs/p19/perf/decode.csv")
    cases = {(r["sample"], r["cpus"]): r for r in scores
             if r["arch"] == arch and r["codec"] in ("AVIF", "HEIC")}
    require(Counter(r["codec"] for r in cases.values()) == {"HEIC": 18, "AVIF": 8},
            "invalid P20 input manifest")
    return cases


def verify_images(arch, rows):
    """Payloads must match the original reference, the SDK and the P20 Rust program."""
    expected = controls(arch)
    for row in rows:
        ref = expected.pop((row["path"], row["cpus"]), None)
        require(ref and row["source"] == "P20" and
                all(row[key] == ref[key] for key in ("arch", "codec", "rgb_sha256", "width", "height")),
                "changed input, budget or RGB8 output")
        for tag in ("original", "rust"):
            require(0 < float(row[tag+"_median_ns"]) < 10**12 and
                    0 < int(row[tag+"_peak_kib"]) < 10**9, "invalid measurement")
    require(not expected, "incomplete SDK panel")


def images(heic, data, download):
    expected = controls(platform.machine())
    data.mkdir(parents=True, exist_ok=True)
    # native.sh has already verified and unpacked the 106 public HEIC files.
    args = SimpleNamespace(data=heic, extra=list(extras(data, download)), download=False)
    for codec, paths in (("HEIC", heic_inputs(args)),
                         ("AVIF", avif_inputs(data, download, avif_only=True))):
        for key, path in paths:
            label = LABELS.get(key, key)
            require(expected[label, "1"]["codec"] == codec, "unaligned controls")
            cpus = (1, 2) if (label, "2") in expected else (1,)
            yield codec, "P20", label, path, digest(path), cpus


def run(args):
    allowed = sorted(os.sched_getaffinity(0))
    require(len(allowed) >= 2, "two CPUs required")
    if args.plain_c:
        args.work.mkdir(parents=True, exist_ok=True)
        compile_client(*C11, PUBLIC/"reference_rgb.c", REFERENCE, "-o", args.work/"rgb8")
        compile_client(*C11, ROOT/"benchmarks/heic-iso/src/rss.c", "-o", args.work/"rss")
    inputs = list(public_inputs(args) if args.small else images(args.heic, args.data, args.download))
    args.rust = args.sdk / "lib/libheif.so.1"
    args.original = REFERENCE
    args.full = args.work / "c-rgb8.csv"
    try:
        benchmark(args, args.work, allowed, inputs)
        with TemporaryDirectory() as directory:
            execute(args, Path(directory).resolve(), allowed, inputs,
                    verify_rgb if args.small else verify_images, plain_c=args.plain_c)
        for file in ("c-rgb8.csv", "c-full-trials.csv"):
            copyfile(args.work / file, args.output / file)
    finally:
        os.sched_setaffinity(0, allowed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("work", "sdk", "data", "output"):
        parser.add_argument("--"+option, type=Path, required=True)
    parser.add_argument("--heic", type=Path, default=TARGET/"heic-public/data")
    parser.add_argument("--avif", type=Path, default=TARGET/"avif-iso/official")
    parser.add_argument("--small", action="store_true", help="use the eight small P13 controls")
    parser.add_argument("--plain-c", action="store_true", help="compile a C11 client independent of libstdc++")
    parser.add_argument("--download", action="store_true")
    run(parser.parse_args())
