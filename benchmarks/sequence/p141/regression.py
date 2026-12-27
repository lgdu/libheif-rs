#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check unpacked Linux job reports against the committed P14.0 inventory."""
from argparse import ArgumentParser
from collections import Counter
import csv
import hashlib
import io
from pathlib import Path
import re

DOCS = Path(__file__).resolve().parents[3] / "docs"
OUTPUT = DOCS / "p141" / "regression.csv"
PANELS = ("linux-summary", "reports-aarch64", "reports-x86_64")
TIMING = {"original_median_ns", "original_peak_kib", "rust_median_ns", "rust_peak_kib"}


def read(path):
    with path.open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def functional(rows):
    return [{k: v for k, v in r.items() if k not in TIMING} for r in rows]


def verify(root):
    previous = {(r["panel"], r["file"]): r for r in read(DOCS / "p140/regression.csv")}
    rgb = read(DOCS / "p13-rgb8.csv")
    output = io.StringIO()
    writer = csv.writer(output, lineterminator="\n")
    writer.writerow(["panel", "file", "rows", "sha256", "identical_to_p140"])
    seen = set()
    for panel in PANELS:
        folder = root / panel
        for path in sorted(folder.rglob("*.csv")):
            name = str(path.relative_to(folder))
            key = panel, name
            before = previous[key]
            rows = read(path)
            assert len(rows) == int(before["rows"]), key
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            same = digest == before["sha256"]
            if name in {"p13-rgb8.csv", "c-rgb8.csv"}:
                baseline = rgb if panel == "linux-summary" else [
                    r for r in rgb if panel == "reports-" + r["arch"]
                ]
                assert functional(rows) == functional(baseline), key
            else:
                assert same, f"Review new results for {key}"
            writer.writerow([panel, name, len(rows), digest, int(same)])
            seen.add(key)
        if panel == "linux-summary":
            continue
        for name in ["c-read.csv", "p13-installed.csv"]:
            states = Counter((r["set"], r["result"]) for r in read(folder / name))
            assert states == {
                ("HEIC", "exact"): 103, ("HEIC", "both-rejected"): 3,
                ("AVIF", "exact"): 247, ("AVIF", "both-rejected"): 3, ("AVIF", "only-rust"): 1,
            }, (panel, name, states)
        frames = Counter((r["codec"], r["comparison"]) for r in read(folder / "c-sequences-public.csv"))
        assert frames == {("HEIC", "exact"): 24, ("AVIF", "exact"): 95}
        tests = (folder / "p141-tests.txt").read_text()
        totals = re.findall(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored;", tests)
        assert sorted(map(int, totals)) == [3, 6, 8, 10], (panel, totals)
        print(panel, "357 inputs, 119 frames, 27 sequence tests")
    assert seen == set(previous), set(previous) - seen
    return output.getvalue()


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Contains " + ", ".join(PANELS))
    parser.add_argument("--check", action="store_true", help="Compare the exact archived run, including timings")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    data = verify(args.root)
    if args.check:
        if data != OUTPUT.read_text():
            raise SystemExit("The run differs from the archived P14.1 checksums")
    else:
        OUTPUT.write_text(data)
