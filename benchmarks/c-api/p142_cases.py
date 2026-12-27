#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay the public libheif 1.23.7 Catch2 programs with both shared libraries.

A case may be skipped at run time when a required codec is absent. Keep skips,
diagnostic lines, and differing outcomes in the report. --check rejects any
change from an explicitly supplied per-case baseline, including missing cases.
"""
import argparse
import csv
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import shlex
import subprocess
import xml.etree.ElementTree as ET

from compare import require
from upstream_cases import replay

# The upstream list puts some private C++ tests below the public API heading.
INTERNAL = {"text_internal", "mini_box", "omaf_boxes"}


def programs(tests, heifio):
    cmake = (tests / "CMakeLists.txt").read_text().split("# --- tests that only access the public API")
    require(len(cmake) == 2, "expected the libheif 1.23.7 test inventory")
    units = re.findall(r"^\s*add_(libheif|heifio)_test\((\w+)\)", cmake[1], re.M)
    suites = {name: kind for kind, name in units
              if name not in INTERNAL and (heifio or kind != "heifio")}
    require("sequence_no_decoder_output" in suites and "encode_grid" in suites, "missing Catch2 programs")
    return suites


def build(args, suites):
    tests = args.source / "tests"
    flags = [os.getenv("CXX", "c++"), "-std=c++20", "-O0", "-g0", "-pthread",
             f"-I{args.prefix}/include", f"-I{tests}", f"-I{args.source}/libheif/api",
             f"-I{args.source}/libheif", f"-I{args.source}"]
    if args.brotli:
        flags.append("-DHAVE_BROTLI=1")
    config = (tests / "test-config.cc.in").read_text()
    config = config.replace("@TESTING_DATA_DIRECTORY@", str(tests / "data"))
    config = config.replace("@LIBHEIFIO_TESTING_DATA_DIRECTORY@", str(tests / "data/heifio"))
    (args.work / "config.cc").write_text(config)
    objects = []
    for unit in [tests / "catch_amalgamated.cpp", tests / "test_utils.cc", args.work / "config.cc"]:
        obj = args.work / (unit.name + ".o")
        subprocess.run([*flags, "-c", unit, "-o", obj], check=True)
        objects.append(obj)

    def compile_suite(name):
        kind = suites[name]
        extra = []
        if kind == "heifio":
            extra = [args.heifio, *shlex.split(args.heifio_libs)]
        subprocess.run([*flags, tests / f"{name}.cc", *objects, *extra, f"-L{args.prefix}/lib",
                        "-lheif", "-o", args.work / name], check=True)

    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        list(pool.map(compile_suite, suites))


def read_cases(directory):
    entries = {}
    for case in ET.parse(directory / "cases.xml").findall("TestCase"):
        lines = set()
        for item in case.iter():
            if item.tag == "OverallResult" or item.get("success") != "false":
                continue
            line = item.get("line", "?")
            # Catch2 reports some assertions from shared test_utils.cc.
            filename = item.get("filename")
            if filename and filename != case.get("filename"):
                line = f"{Path(filename).name}#L{line}"
            lines.add(line)
        entries[case.attrib["name"]] = (case.attrib["line"], " ".join(sorted(lines)))
    return entries


def case_rows(work, name, left, right):
    require(left.keys() == right.keys(), name)
    original = read_cases(work / "original" / name)
    candidate = read_cases(work / "candidate" / name)
    for label, (line, failures) in original.items():
        require(candidate[label][0] == line, label)
        source = f"tests/{name}.cc#L{line}"
        yield [name, label, source, left[label][0], failures, right[label][0], candidate[label][1]]


def panel(args):
    args.work.mkdir(parents=True, exist_ok=True)
    suites = programs(args.source / "tests", args.heifio)
    if args.suite:
        suites = {name: suites[name] for name in dict.fromkeys(args.suite)}
    if not args.replay:
        build(args, suites)
    require(not args.original.samefile(args.rust), "both providers point to the same library")
    plugins = args.plugins or args.work / "empty"
    if not args.plugins:
        plugins.mkdir(exist_ok=True)
        require(not any(plugins.iterdir()), "plugin isolation directory is not empty")
    os.environ["LIBHEIF_PLUGIN_PATH"] = str(plugins)
    records = []
    for name in suites:
        left = replay(args.work, name, args.original, "original")
        right = replay(args.work, name, args.rust, "candidate")
        records.extend(case_rows(args.work, name, left, right))
    report = args.output or args.work / "p142-cases.csv"
    require(not args.check or report.resolve() != args.check.resolve(), "report would overwrite baseline")
    with report.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow("suite case source original original_lines rust rust_lines".split())
        writer.writerows(records)
    count = sum(r[3] == r[5] == "pass" for r in records)
    skipped = sum("skip" in (r[3], r[5]) for r in records)
    print(f"{len(suites)} suites, {len(records)} cases, {count} paired passes, {skipped} with skips")
    if args.check:
        require(report.read_bytes() == args.check.read_bytes(), f"Catch2 results changed, inspect {report}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "prefix", "source", "original", "rust"):
        parser.add_argument("--" + field, type=lambda p: Path(p).absolute(), required=True)
    for field in ("plugins", "heifio", "check", "output"):
        parser.add_argument("--" + field, type=lambda p: Path(p).absolute())
    parser.add_argument("--heifio-libs", default="-ltiff -ljpeg -lpng -lz -lwebpmux -lwebp")
    parser.add_argument("--brotli", action="store_true", help="include upstream Brotli generic unci inputs")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--suite", action="append", help="one upstream target, repeat to select several")
    parser.add_argument("--replay", action="store_true", help="use existing programs in --work")
    panel(parser.parse_args())
