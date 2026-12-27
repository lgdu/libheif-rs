#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run libheif 1.23.7's exact VFR cases with contiguous samples grouped before splitting."""

import argparse
import csv
import os
from pathlib import Path
import subprocess
import sys
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "benchmarks/c-api"))
from upstream_cases import replay, require

SUITE = "sequence_vfr_durations"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("prefix", "source", "original", "rust", "plugins"):
        parser.add_argument("--" + arg, required=True, type=Path)
    parser.add_argument("--work", type=Path, default=ROOT / "target/p141f/vfr")
    parser.add_argument("--catch-object", type=Path, help="Reuse the P14.2 Catch2 object")
    parser.add_argument("--check", type=Path)
    args = parser.parse_args()
    require(not args.original.samefile(args.rust), "providers point to the same library")
    work = args.work.resolve()
    work.mkdir(exist_ok=True, parents=True)
    tests = args.source / "tests"
    flags = [os.getenv("CXX", "c++"), "-std=c++20", "-O0", "-g0", "-pthread",
             f"-I{args.prefix}/include", f"-I{tests}", f"-I{args.source}/libheif/api"]
    catch = args.catch_object or work / "catch_amalgamated.cpp.o"
    if not args.catch_object:
        subprocess.run([*flags, "-c", tests / "catch_amalgamated.cpp", "-o", catch], check=True)
    subprocess.run([*flags, "-include", HERE / "vfr_layout.hpp", tests / f"{SUITE}.cc",
                    catch, f"-L{args.prefix}/lib", "-lheif", "-o", work / SUITE], check=True)

    os.environ["LIBHEIF_PLUGIN_PATH"] = str(args.plugins.resolve(strict=True))
    rows = []
    for label, lib in (("original", args.original), ("rust", args.rust)):
        directory = work / label / SUITE
        audit = directory / "vfr-chunks.log"
        audit.unlink(missing_ok=True)
        result = replay(work, SUITE, lib.absolute(), label)
        require(len(result) == 3 and all(v[0] == "pass" for v in result.values()), (label, result))
        totals = ET.parse(directory / "cases.xml").find("OverallResults")
        require(totals is not None and totals.get("successes") == "1466", label)
        # Four AV1 cases and four FFmpeg (AV1/HEVC) cases split an intra stream.
        counts = audit.read_text().splitlines()
        require(len(counts) == 8 and set(counts) <= {"1", "3"}, (label, counts))
        rows.append([label, len(result), totals.get("successes"), counts.count("1"), counts.count("3")])

    report = work / "vfr-layout.csv"
    with report.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow("library cases_passed assertions_passed one_chunk_inputs three_chunk_inputs".split())
        writer.writerows(rows)
    if args.check:
        require(report.read_bytes() == args.check.read_bytes(), f"{report} differs from {args.check}")
    print(report, rows)


if __name__ == "__main__":
    main()
