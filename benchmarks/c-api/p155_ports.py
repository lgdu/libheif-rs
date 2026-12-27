#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify a one-to-one map between newly ported upstream cases and executed Rust tests."""
from collections import Counter
from pathlib import Path
import argparse
import csv
import re

ROOT = Path(__file__).resolve().parents[2]


def rows(name):
    with (ROOT / "docs" / (name + ".csv")).open() as f:
        return list(csv.DictReader(f))


def mapping():
    pending = {(r["suite"], r["source"]): r for r in rows("p142-scope") if r["port"] != "已移植"}
    if Counter(r["port"] for r in pending.values()) != {"未移植": 136, "部分移植": 7}:
        raise ValueError("Internal baseline changed")
    # The HEVC brand suite also replays a previously ported track case.
    # Verify it without charging it against the 143 pending positions.
    refresh = ("hevc_brands", "tests/hevc_brands.cc#L347")
    pending[refresh] = next(r for r in rows("p142-scope")
                            if r["source"] == refresh[1] and r["port"] == "已移植")
    mapping = {}
    tests = set()
    for group, n in (("codec", 44), ("pixels", 51), ("boxes", 49)):
        items = rows("p155-" + group)
        if len(items) != n:
            raise ValueError((group, len(items), n))
        for r in items:
            key = (r["suite"], r["source"])
            origin = pending.pop(key)
            if origin["case"] != r["case"]:
                raise ValueError(f"Changed case at {key}")
            path, name = r["test_path"], r["evidence"]
            if (path, name) in tests or name not in (ROOT / path).read_text():
                raise ValueError(f"Duplicate or missing Rust test {path} {name}")
            tests.add((path, name))
            report = "p155-core"
            if name == "sharp_yuv_rejects_out_of_range_samples":
                report = "p155-sharp"
            elif path.startswith("crates/heif-capi/"):
                report = "capi"
            elif path.startswith("crates/heif-heic/"):
                report = "p155-heic"
            elif path == "crates/heif-core/tests/hevc_brands.rs":
                report = "p155-brands"
            mapping[key] = (report, name, path)
    if pending:
        raise ValueError(pending.keys())
    return mapping


def verify(reports, output):
    seen = {}
    matched = []
    for (suite, src), (report, name, path) in sorted(mapping().items()):
        if report not in seen:
            text = (reports / (report + ".txt")).read_text()
            passed = re.findall(r"^test (.+) \.\.\. ok$", text, re.M)
            count = re.findall(r"^test result: ok\. (\d+) passed; 0 failed; 0 ignored;", text, re.M)
            if count != [str(len(passed))] or len(passed) != len(set(passed)):
                raise ValueError(f"Missing or duplicate results in {report}")
            seen[report] = passed
        choices = [t for t in seen[report] if t == name or t.endswith("::" + name)]
        if len(choices) != 1:
            raise ValueError((suite, src, report, path, name, choices))
        matched.append([suite, src, path, choices[0], "pass"])
    if len({(r[2], r[3]) for r in matched}) != 144:
        raise ValueError("Repeated port")
    with output.open("w") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["suite", "source", "path", "test", "result"])
        w.writerows(matched)
    print("143 new ports and one existing port verified in", {k: len(v) for k, v in seen.items()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    verify(**vars(parser.parse_args()))
