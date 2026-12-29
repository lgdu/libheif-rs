#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare dated package resolution with P20's earlier independent offline rebuild."""
import argparse
import csv
import re
from pathlib import Path

BASELINE = Path(__file__).resolve().parents[2] / "docs/p20/offline.csv"
ARCHES = ("aarch64", "x86_64")
INPUTS = ("image", "image_id", "debs", "installed", "pins", "lock_sha256",
          "inputs_sha256", "installed_sha256", "stable_exports")
HASHES = ("archive", "shared", "static", "decoder", "discovery", "inputs", "manifest")


def read(path):
    with path.open() as handle:
        return list(csv.DictReader(handle))


def check_snapshot(before, now, default, commit):
    for rows in before, now, default:
        if sorted(row["arch"] for row in rows) != list(ARCHES):
            raise ValueError("Missing or duplicate architecture")
    for arch in ARCHES:
        old, current, release = [
            next(row for row in table if row["arch"] == arch) for table in (before, now, default)
        ]
        if old["commit"] == commit or current["commit"] != commit or release["commit"] != commit:
            raise ValueError(f"{arch} unexpected revisions")
        for field in INPUTS:
            if old[field] != current[field]:
                raise ValueError(f"{arch} changed snapshot field {field}")
        if "466" != current["stable_exports"]:
            raise ValueError(f"{arch} changed C ABI")
        if any(not re.fullmatch("[0-9a-f]{64}", release[field]) for field in HASHES):
            raise ValueError(f"{arch} incomplete SDK digests")
        if len({release[field] for field in HASHES}) != len(HASHES):
            raise ValueError(f"{arch} unexpected duplicate binary or manifest")
        if release["archive"] == current["tar_sha256"] or release["shared"] == current["library_sha256"]:
            raise ValueError(f"{arch} expected distinct upstream and bundled decoder SDKs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--commit", required=True)
    args = parser.parse_args()
    rows = []
    for arch in ARCHES:
        row, = read(args.root / f"{arch}-default-sdk.csv")
        if row["arch"] != arch:
            raise ValueError("Wrong architecture")
        recorded = (args.root / f"{arch}-discovery.sha256").read_text().split()
        if recorded != [row["discovery"], "target/release/libheif.so"]:
            raise ValueError(f"{arch} plugin discovery hash differs from the SDK record")
        rows.append(row)
    check_snapshot(read(BASELINE), read(args.root / "offline.csv"), rows, args.commit)
    with (args.root / "default-sdk.csv").open("w") as out:
        writer = csv.DictWriter(out, fieldnames=("arch", "commit", *HASHES), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
