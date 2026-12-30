#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Isolate changes to native NEON and translated SSE4.1 entries in a disposable build.

The installed preview, controls and all pixel kernels are left untouched. Test
both enabling and disabling entries because a later filter can mask a change.
"""

import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import sys
import tempfile

from vvc_dispatch import linked, planes, require, run

GATE = """
#ifndef P224_DISPATCH_SELECTOR
#define P224_DISPATCH_SELECTOR
#include <cstdlib>
#include <cstring>
static inline bool p224_enable(const char* family, const char* group, const char* entry) {
    const char* only = std::getenv("P224_ONLY");
    const char* omit = std::getenv("P224_OMIT");
    return (!only || !std::strcmp(family, only) || !std::strcmp(group, only) || !std::strcmp(entry, only))
        && (!omit || (std::strcmp(family, omit) && std::strcmp(group, omit) && std::strcmp(entry, omit)));
}
#endif
"""


def instrument(work):
    groups = {}
    start = re.compile(r"^void (\w+)::_init\w+(?:ARM<NEON>|X86)\(\)\s*\{\n(.*?)^\}", re.S | re.M)
    assignment = re.compile(r"^([ \t]+)([\w.]+(?:\[\w+ *\])*)\s*=[^;\n]*;", re.M)

    def init(block):
        group = f"{family}.{block[1]}"
        require(group not in groups, f"duplicate {group}")
        groups[group] = []

        def gate(line):
            name = f"{group}.{line[2].replace(' ', '')}"
            groups[group].append(name)
            return (
                f'{line[1]}{{ if (::p224_enable("{family}", "{group}", "{name}")) {line[0].lstrip()} }}'
            )

        result = assignment.sub(gate, block[0])
        require(len(groups[group]) == block[2].count(";") > 0, f"unexpected table {group}")
        return result

    # On an ARM build the SSE4.1 table normally runs first through SIMDe.
    # Native NEON replaces only part of it. Gate both sets of assignments.
    for family, files in [("neon", "arm/neon/*cpp"), ("simde", "x86/*X86.h")]:
        for src in sorted((work / "vvdec/source/Lib/CommonLib").glob(files)):
            data, count = start.subn(init, src.read_text())
            if count:
                src.write_text(GATE + data)
        require(sum(g.startswith(family + ".") for g in groups) == 12, f"review {family} tables")
    directory = work / "deps/diagnostic"
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "tables.json").write_text(json.dumps(groups, indent=2) + "\n")
    print("NEON dispatch entries", sum(map(len, groups.values())))


def diagnose(output):
    base = Path(os.environ["VVC_VECTOR_DIR"])
    head = Path(os.environ["VVC_PREVIEW"]) / "deps"
    app, lib = head / "bin/vvdecapp", head / "diagnostic"
    env = os.environ.copy()
    for name in ("LD_PRELOAD", "P224_ONLY", "P224_OMIT"):
        env.pop(name, None)
    env["LD_LIBRARY_PATH"] = str(lib) + ":" + env["LD_LIBRARY_PATH"]
    require(linked(app, env, "libvvdec.so.3").samefile(lib / "libvvdec.so.3"), "wrong diagnostic")
    groups = json.loads((lib / "tables.json").read_text())
    vectors = sorted(base.glob("*.266"))
    with (base.parent / "vvc-dispatch.csv").open() as f:
        expected = {
            (r["encoder"] + "-" + r["quality"], r["plane"]): r["direct_sha256"]
            for r in csv.DictReader(f)
            if r["version"] == "3.4.0-dev" and r["dispatch"] == "neon"
        }
    require(len(vectors) == 9 and len(expected) == 27, "missing clean NEON baseline")

    def replay(scope, mode, selector):
        options = env.copy()
        if mode != "all":
            options["P224_" + mode.upper()] = selector
        cases, changed, total, peak, vs_clean = 0, 0, 0, 0, 0
        digest = sha256()
        for vector in vectors:
            log = run([app, "--simd", "1", "-t", "1", "-b", vector, "-o", output], options)
            require(re.findall(rb"SIMD=([^;\]]+)", log) == [b"NEON"], "not using NEON")
            data = output.read_bytes()
            output.unlink()
            digest.update(data)
            results = list(planes(data, vector.with_suffix(".yuv").read_bytes()))
            cases += any(row[2] for row in results)
            for row in results:
                changed += bool(row[2])
                total += row[2]
                peak = max(peak, row[5])
                vs_clean += row[6] != expected[vector.stem, row[0]]
        yield [scope, mode, selector, cases, changed, total, peak, vs_clean, digest.hexdigest()]

    (all_on,) = replay("control", "all", "")
    (all_off,) = replay("control", "only", "none")
    require(all_on[7] == 0, "instrumentation changed clean NEON output")
    yield all_on
    yield all_off
    for family in ("neon", "simde"):
        yield from replay("family", "only", family)
    for group, entries in sorted(groups.items()):
        (only,) = replay("table", "only", group)
        (omit,) = replay("table", "omit", group)
        yield only
        yield omit
        if only[4] or omit[7]:
            for slot in entries:
                yield from replay("entry", "only", slot)
                yield from replay("entry", "omit", slot)


def check():
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(diagnose(Path(tmp) / "pixels.yuv"))
    file = Path(os.environ["VVC_VECTOR_DIR"]).parent / "vvc-neon.csv"
    with file.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(
            "scope mode selector files_changed planes_changed samples_changed max_delta planes_changed_vs_neon output_sha256".split()
        )
        writer.writerows(rows)
    for row in rows:
        if row[3] and row[1] == "only" or row[7] and row[1] == "omit":
            print(*row[:-1])
    require(rows[1][4] == 0, "disabling SIMD entries failed to restore scalar output")


if __name__ == "__main__":
    if sys.argv[1:] == ["instrument"]:
        instrument(Path.cwd())
    elif sys.argv[1:] == ["check"]:
        check()
    else:
        raise SystemExit("expected instrument or check")
