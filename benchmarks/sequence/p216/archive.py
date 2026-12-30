#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Re-run the P11 cross-readers against their archived tables.

Build the five workers and their 1.23.7 references under separate
<work>/<format> trees as described by benchmarks/sequence/build-*.sh.
Each directory must contain the JUnit reports for the original codecs.
"""
import argparse
import csv
import hashlib
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
PANELS = {
    "avc": "upstream lossless aperture lengths switch reorder encoding interop",
    "vvc": "upstream latency lengths aperture switch reorder lossless encoding interop",
    "jpeg": "budget encoding interop hidden",
    "j2k": "encoding interop upstream levels",
    "uncompressed": "inputs interop upstream",
}


def collect(work, replay=True):
    for codec, names in PANELS.items():
        directory = work / codec
        if replay:
            subprocess.run([sys.executable, HERE / f"{codec}.py", "--work", directory, "--check"], check=True)
        for name in names.split():
            file = f"{codec}-{name}.csv"
            current = (directory / file).read_bytes()
            if current != (ROOT / "docs" / file).read_bytes():
                raise ValueError(f"P11 changed in {file}")
            with (directory / file).open(newline="") as handle:
                count = len(list(csv.reader(handle))) - 1
            yield codec, file, count, hashlib.sha256(current).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--collect-only", action="store_true", help="Use the five just-completed replays")
    args = parser.parse_args()
    rows = list(collect(args.work.resolve(), not args.collect_only))
    with args.report.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["codec", "file", "rows", "sha256"])
        writer.writerows(rows)
    print(len(rows), "tables,", sum(row[2] for row in rows), "data rows")
