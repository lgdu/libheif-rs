#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Index the Linux public panels and compare P21 observations across architectures."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path
import shutil

DOCS = Path(__file__).resolve().parents[2] / "docs"
ARCHES = ("aarch64", "x86_64")
P21 = {"collections": 8, "extents": 12, "prefixes": 50, "runtime": 23, "tiles": 12, "icc": 56}


def read(path):
    with path.open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    if not rows or any(None in row or None in row.values() for row in rows):
        raise ValueError(f"invalid table: {path}")
    return rows


def validate_pair(name, first, second):
    if len(first) != P21[name] or len(second) != P21[name]:
        raise ValueError(f"wrong number of {name} observations")
    for a, b in zip(first, second, strict=True):
        if name == "icc" and a["reference"].startswith("Little CMS "):
            # A library version and last-bit rounding are host properties.
            pixels = 1728 if a.get("direction_or_format") == "display" else 128
            for row in (a, b):
                if not row["reference"].startswith("Little CMS ") or not (
                        0 <= int(row["max_delta_rgb16"]) <= 4 and int(row["pixels"]) == pixels):
                    raise ValueError(f"unexpected ICC result {row}")
            for field in ("reference", "max_delta_rgb16"):
                a = {k: v for k, v in a.items() if k != field}
                b = {k: v for k, v in b.items() if k != field}
        if a != b or (name == "tiles" and (a["libheif_planes"], a["rust_planes"]) != ("same", "same")):
            raise ValueError(f"{name} observations differ: {a}, {b}")


def collect(root, summary):
    baseline = read(DOCS / "p20/regression.csv")
    previous = {(r["panel"], r["file"]): r for r in baseline}
    if len(previous) != len(baseline) or len(previous) != 157:
        raise ValueError("unexpected P20 manifest")
    paths = {(p, f): (summary if p == "linux-summary" else root / p) / f for p, f in previous}
    for name in P21:
        files = []
        for arch in ARCHES:
            panel, file = f"reports-{arch}", f"p21/{name}.csv"
            paths[panel, file] = root / panel / file
            files.append(read(root / panel / file))
        validate_pair(name, *files)
    records = []
    for key, path in sorted(paths.items()):
        n = len(read(path))
        digest = sha256(path.read_bytes()).hexdigest()
        same = ""
        if key in previous:
            if int(previous[key]["rows"]) != n:
                raise ValueError(f"changed panel size: {key}")
            same = int(digest == previous[key]["sha256"])
        records.append([*key, n, digest, same])
    with (summary / "regression.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["panel", "file", "rows", "sha256", "identical_to_p20"])
        writer.writerows(records)
    for arch in ARCHES:
        for name in P21:
            shutil.copyfile(root / f"reports-{arch}/p21/{name}.csv", summary / f"{arch}-{name}.csv")
    print(len(records), "reports,", sum(r[-1] == 1 for r in records), "unchanged from P20")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--summary", type=Path, required=True)
    args = parser.parse_args()
    collect(args.root, args.summary)
