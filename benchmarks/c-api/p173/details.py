#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit libheif Catch2 branch mappings, running only the newly instrumented Rust tests."""
import argparse
from collections import Counter, defaultdict
import csv
from itertools import product
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/compatibility"))
from catalog import VERSION, source_files
from cases import inventory


def read(name):
    with (ROOT / name).open() as stream:
        return {row["source"]: row for row in csv.DictReader(stream)}


def parents(archive):
    tables = defaultdict(list)
    inventory(source_files(archive), tables)
    details = tables["test-details"]
    if len(details) != 210 or len({r.origin for r in details}) != 210:
        raise ValueError("Review release branch inventory")
    for r in sorted(details, key=lambda r: (r.group, int(r.origin.split("#L")[1]))):
        case, = (c for c in tables["test-cases"]
                 if c.group == r.group and r.detail.startswith(c.name + " / "))
        if case.verification == "上游停用" or r.verification == "上游停用":
            raise ValueError(f"Inactive branch {r.origin}")
        yield r, case.origin


def run_tests(work, ports):
    records = defaultdict(list)
    for package, feature in (("heif-core", "compression"), ("heif-capi", "header-compression")):
        tests = {p["test"]: p["suite"] for p in ports if p["path"].startswith(f"crates/{package}/")}
        cmd = ["cargo", "test", "--locked", "--offline", "-p", package, "--features", feature,
               "--lib", "--", "--exact", "--test-threads=1", "--show-output", *sorted(tests)]
        path = work / (package + ".log")
        with path.open("w") as stream:
            result = subprocess.run(cmd, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT)
        text = path.read_text()
        passed = re.findall(r"^test (\S+) \.\.\. ok$", text, flags=re.M)
        if result.returncode or sorted(passed) != sorted(tests) or (
                f"test result: ok. {len(tests)} passed; 0 failed; 0 ignored;" not in text):
            raise RuntimeError(f"Unexpected Rust test results in {path}")
        test = None
        for line in text.splitlines():
            if m := re.fullmatch(r"---- (\S+) stdout ----", line):
                test = m[1]
            if not line.startswith("p173 "):
                continue
            for field in re.split(r" (?=\d+=)", line[5:]):
                number, value = field.split("=", 1)
                if not value or "|" in value:
                    raise ValueError(line)
                source = f"tests/{tests[test]}.cc#L{int(number)}"
                records[(source, test)].append(value)
        print(f"{package}: {len(tests)} named Rust tests passed")
    by_source = {src: v for (src, _), v in records.items()}
    if "tests/conversion.cc#L1186" not in by_source:
        raise ValueError("Set HEIF_RS_SHARPYUV_DIR to run conversion.cc:1186 with libsharpyuv")
    validate_combinations(by_source)
    return records


def validate_combinations(values):
    def tuples(suite, *lines):
        return list(zip(*(values[f"tests/{suite}.cc#L{line}"] for line in lines), strict=True))

    if tuples("image_description_metadata", 417, 422, 423) != list(
            product("012", ("false", "true"), ("false", "true"))):
        raise ValueError("Expected 3 descriptions x 2 RGB choices x 2 autocorrect choices")
    for base in (504, 554):
        if (tuples("conversion", base) != [("false",)] + [("true",)] * 6
                or tuples("conversion", base + 6, base + 9) != list(product("123", "12"))):
            raise ValueError("Expected default and six strict sampling preferences")
    if tuples("conversion", 576, 578) != [("1728", "1728")] * 7:
        raise ValueError("Expected 1,728 unsupported conversions per sampling preference")


def audit(a):
    a.work.mkdir(parents=True, exist_ok=True)
    cases = list(parents(a.archive))
    p15 = read("docs/p15/ports.csv")
    p16 = read("docs/p16/port-details.csv")
    p16_tests = read("docs/p16/ports.csv")
    history = {}
    for line in (ROOT / "tools/compatibility/status.tsv").read_text().splitlines():
        fields = line.split("\t")
        if fields[0] == "test-details" and fields[6] == "已验证":
            history[fields[4]] = fields
    current = {case: p15[case] for r, case in cases if r.origin not in history and r.origin not in p16}
    if len(current) != 22 or any(p["result"] != "pass" for p in current.values()):
        raise ValueError("Review P15 unit test mappings")
    records = run_tests(a.work, current.values())
    out = a.work / "ports-details.csv"
    counts = Counter()
    with out.open("w") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["suite", "source", "kind", "case_source", "evidence", "test", "values", "scope"])
        for r, case in cases:
            if row := p16.get(r.origin):
                if (row["case_source"] != case or row["test"] != p16_tests[case]["test"]
                        or row["original"] != "pass" or row["rust"] != "pass"):
                    raise ValueError(r.origin)
                evidence, test, values = "docs/p16/port-details.csv", row["test"], row["values"]
                scope = "dual-port"
            elif fields := history.get(r.origin):
                if fields[1:4] != [r.kind, r.group, r.name]:
                    raise ValueError(r.origin)
                evidence, test, values = fields[8], "", ""
                scope = "prior"
            else:
                port = current[case]
                evidence, test = port["path"], port["test"]
                values = "|".join(records.pop((r.origin, test)))
                scope = "rust"
                if r.group == "conversion" and r.origin.split("#L")[1] in ("526", "528"):
                    scope = "matrix-subset"
                if r.origin == "tests/conversion.cc#L1838":
                    # Validate bypass as well as pixel equivalence. The
                    # adapter selects the conversion, the core converts.
                    companion = current["tests/conversion.cc#L1042"]
                    extra = records.pop((r.origin, companion["test"]))
                    if extra != ["RGB-8-8-16", "RGB-8-8-8", "signed-8", "signed-16"]:
                        raise ValueError("Check SDR selection and uniform 8-bit bypass")
                    values += "|" + "|".join(extra)
                    evidence += " " + companion["path"]
                    test += "|" + companion["test"]
            counts[scope] += 1
            writer.writerow([r.group, r.origin, r.kind, case, evidence, test, values, scope])
    if records or counts != {"prior": 93, "dual-port": 28, "rust": 87, "matrix-subset": 2}:
        raise ValueError(f"Review branch evidence: {counts}, {records}")
    if a.check and out.read_bytes() != (ROOT / "docs/p17" / out.name).read_bytes():
        raise ValueError(f"Review changed assertion results in {out}")
    print(f"Verified {len(cases)} branch mappings: {dict(counts)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, default=ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--check", action="store_true")
    audit(parser.parse_args())
