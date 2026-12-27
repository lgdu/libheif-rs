#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile Catch2 XML sections by source location, not by a parent case's status."""
import argparse
from collections import Counter, defaultdict
import csv
from pathlib import Path
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]


def sections(directory, suite):
    records = defaultdict(list)
    for node in ET.parse(directory / suite / "cases.xml").iter("Section"):
        line = node.attrib["line"]
        src = "tests/" + Path(node.attrib["filename"]).name + "#L" + line
        tally = node.find("OverallResults")
        if tally is None or tally.attrib["skipped"] != "false" or int(tally.attrib["expectedFailures"]):
            raise ValueError(f"Review skipped or expected failures in {src}")
        records[src].append((node.attrib["name"], int(tally.attrib["successes"]), int(tally.attrib["failures"])))
    return records


def reconcile(work, plugin_work):
    def suites(name):
        with (ROOT / f"docs/p142-{name}.csv").open() as stream:
            return {r["suite"] for r in csv.DictReader(stream)}
    roots, extra = suites("cases"), suites("conditional")
    with (ROOT / "docs/compatibility/test-details.csv").open() as stream:
        expected = {(r[1], r[9]) for r in csv.reader(stream) if r[1] in roots and r[0] in {"SECTION", "DYNAMIC_SECTION"}}
    rows = []
    for suite in sorted(roots):
        folder = plugin_work if suite in extra else work
        left, right = (sections(folder / provider, suite) for provider in ("original", "candidate"))
        if not right.keys() <= left.keys():
            raise ValueError(f"Additional Rust branches in {suite}")
        for src, first in left.items():
            expected.remove((suite, src))
            second = right.get(src, [])
            if sum(x[2] for x in first):
                raise ValueError(f"Original failure at {src}")
            failures = sum(x[2] for x in second)
            if failures:
                result = "fail"
            elif not second:
                result = "not-reached"
            elif Counter(x[0] for x in first) != Counter(x[0] for x in second):
                result = "partial"
            else:
                result = "pass"
            rows.append([suite, src, len(first), len(second), sum(x[1] for x in first),
                         sum(x[1] for x in second), failures, result])
    if expected or len(rows) != 60:
        raise ValueError(f"Review upstream sections {expected}")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "plugin-work", "output"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    results = reconcile(args.work, args.plugin_work)
    with args.output.open("w", newline="") as stream:
        out = csv.writer(stream, lineterminator="\n")
        out.writerow("suite source original_runs rust_runs original_pass rust_pass rust_fail result".split())
        out.writerows(results)
    print(Counter(r[-1] for r in results))
