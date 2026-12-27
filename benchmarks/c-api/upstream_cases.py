#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build unchanged libheif 1.23.7 Catch2 translation units against public headers."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import xml.etree.ElementTree as ET

from compare import require
from p134 import write

SUITES = ("cxx_wrapper", "component_descriptions", "item_properties", "item_writing",
          "sequence_null_options", "tai", "encode_grid", "encode_handle_queries")


def build(d, src, prefix):
    d.mkdir(exist_ok=True)
    tests = src / "tests"
    template = (tests / "test-config.cc.in").read_text()
    (d / "config.cc").write_text(template.replace("@TESTING_DATA_DIRECTORY@", str(tests / "data"))
                                .replace("@LIBHEIFIO_TESTING_DATA_DIRECTORY@", str(tests / "data/heifio")))
    flags = [os.getenv("CXX", "c++"), "-std=c++20", "-O0", "-g0", "-pthread",
             f"-I{prefix}/include", f"-I{tests}", f"-I{src}/libheif/api"]
    objects = []
    for unit in [tests / "catch_amalgamated.cpp", tests / "test_utils.cc", d / "config.cc"]:
        obj = d / (unit.name + ".o")
        subprocess.run([*flags, "-c", unit, "-o", obj], check=True)
        objects.append(obj)
    for name in SUITES:
        subprocess.run([*flags, tests / f"{name}.cc", *objects, f"-L{prefix}/lib",
                        "-lheif", "-o", d / name], check=True)


def replay(d, suite, lib, label):
    cwd = d / label / suite
    cwd.mkdir(exist_ok=True, parents=True)
    env = dict(os.environ, LD_LIBRARY_PATH=f"{lib.parent}:{os.getenv('LD_LIBRARY_PATH', '')}", LD_BIND_NOW="1")
    exe = d / suite
    link = subprocess.check_output(["ldd", exe], env=env, text=True)
    match = re.search(r"libheif.so.1 => (\S+)", link)
    require(match and lib.samefile(match[1]), "unexpected provider")
    report = cwd / "cases.xml"
    report.unlink(missing_ok=True)
    result = subprocess.run([exe, "-r", "xml", "--rng-seed", "135", "-o", report],
                            cwd=cwd, env=env, capture_output=True, timeout=240)
    require(result.returncode >= 0, f"{suite} terminated with signal {-result.returncode}")
    xml = ET.parse(report)
    entries = {}
    for case in xml.findall("TestCase"):
        end = case.find("OverallResult")
        name = case.attrib["name"]
        require(end is not None and name not in entries, name)
        verdict = ("skip" if int(end.attrib["skips"]) else
                   "pass" if end.attrib["success"] == "true" else "fail")
        lines = sorted({e.get("line", "?") for e in case.iter() if e.get("success") == "false" and e is not end})
        entries[name] = (verdict, " ".join(lines))
    totals = xml.find("OverallResultsCases")
    require(entries and totals is not None and int(totals.attrib["failures"]) ==
            sum(v[0] == "fail" for v in entries.values()), suite)
    return entries


def panel(args):
    d = args.work / "upstream-tests"
    if not args.replay:
        build(d, args.prefix.parent / "libheif-1.23.7", args.prefix)
    rows = []
    for suite in SUITES:
        left = replay(d, suite, args.extra, "original")
        right = replay(d, suite, args.rust, "candidate")
        require(left.keys() == right.keys(), suite)
        for name, values in left.items():
            rows.append((suite, name, *values, *right[name]))
    write(args.work / "p13-catch.csv", "suite case original original_lines rust rust_lines", rows)
    print("Catch2 cases:", len(rows), "paired passes:", sum(r[2] == r[4] == "pass" for r in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for field in ("prefix", "work", "rust", "extra"):
        parser.add_argument("--" + field, type=Path, required=True)
    parser.add_argument("--replay", action="store_true")
    panel(parser.parse_args())
