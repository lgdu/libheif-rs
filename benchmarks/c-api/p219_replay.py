#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Index the local x86-64 reruns only after comparing all 20 files byte for byte."""

import argparse
import csv
from hashlib import sha256
from pathlib import Path
from platform import machine

from p21_report import DOCS

# Fresh output relative to the working directory, archived report and real client.
CHECKS = (
    ("layers-av1.csv", "p16/layers-av1.csv", "benchmarks/avif-gain/layers.c"),
    ("wide/c-planes.csv", "c-planes.csv", "benchmarks/c-api/planes.py"),
    ("wide/c-planes-alpha.csv", "c-planes-alpha.csv", "benchmarks/c-api/planes.py"),
    ("bin/annotation-updates.csv", "annotation-updates.csv", "benchmarks/sequence/updates.py"),
    ("images.csv", "p17/images.csv", "benchmarks/c-api/p172_images.py"),
    ("bin/sequence-players.csv", "sequence-players.csv", "benchmarks/sequence/players.py"),
    ("bin/sequence-legacy-alpha.csv", "sequence-legacy-alpha.csv", "benchmarks/sequence/legacy.py"),
    (
        "bin/sequence-legacy-controls.csv",
        "sequence-legacy-controls.csv",
        "benchmarks/sequence/legacy.py",
    ),
    ("bin/sequence-export.csv", "sequence-export.csv", "benchmarks/sequence/export.py"),
    (
        "bin/sequence-export-alpha.csv",
        "sequence-export-alpha.csv",
        "benchmarks/sequence/export_alpha.py",
    ),
    ("bin/sequence-remux.csv", "sequence-remux.csv", "benchmarks/sequence/remux.py"),
    ("avif/avif-sequence.csv", "avif-sequence.csv", "benchmarks/avif-gain/sequence.py"),
    ("avif/avif-seek.csv", "avif-seek.csv", "benchmarks/avif-gain/sequence.py"),
    ("avif/avif-tracks.csv", "avif-tracks.csv", "benchmarks/avif-gain/sequence.py"),
    ("avif/avif-delay.csv", "avif-delay.csv", "benchmarks/avif-gain/sequence.py"),
    ("avif/avif-edits.csv", "avif-edits.csv", "benchmarks/avif-gain/sequence.py"),
    ("heic-sequence.csv", "heic-sequence.csv", "benchmarks/heic-public/sequence.py"),
    ("heic-seek-aux.csv", "heic-seek-aux.csv", "benchmarks/heic-public/seek_aux.py"),
    ("heic-seek.csv", "heic-seek.csv", "benchmarks/heic-public/seek.py"),
    ("heic-reorder.csv", "heic-reorder.csv", "benchmarks/heic-public/reorder.py"),
)


def compare(work, docs=DOCS):
    rows = []
    for path, archive, client in CHECKS:
        report = work / path
        expected = docs / archive
        if report.samefile(expected):
            raise ValueError(f"{report}: expected a separate run")
        data = report.read_bytes()
        if data != expected.read_bytes():
            raise ValueError(f"{report}: result differs from {expected}")
        if not (docs.parent / client).is_file():
            raise FileNotFoundError(client)
        with report.open(newline="") as stream:
            count = sum(1 for _ in csv.DictReader(stream))
        if count < 1:
            raise ValueError(f"{report}: empty result")
        rows.append(("x86_64", client, archive, count, sha256(data).hexdigest()))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if machine() != "x86_64":
        parser.error("replay and index on Linux x86-64")
    rows = compare(args.work)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    with args.output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(("arch", "client", "report", "rows", "sha256"))
        writer.writerows(rows)
    print(f"{len(rows)} archived reports reproduced, {sum(r[3] for r in rows)} rows")


if __name__ == "__main__":
    main()
