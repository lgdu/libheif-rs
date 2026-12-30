#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Join two verify-only HDR runs and a local orientation audit, publishing counts only."""

import argparse
import csv
import json
import re
from collections import Counter
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    with path.open(newline="") as f:
        rows = list(csv.DictReader(f))
    by_name = {row["name"]: row for row in rows}
    require(len(rows) == len(by_name) == 15 and "" not in by_name, "wrong local corpus")
    return by_name


def verified(root, workers):
    meta = json.loads((root / "metadata.json").read_text())
    require(meta["mode"] == "hdr" and meta["accepted"] == 15, "incomplete HDR run")
    require(
        meta["composite_workers"] == workers
        and len(set(meta["cpus"])) == workers
        and meta["threads"]["D"] == workers,
        "unexpected thread configuration",
    )
    rows = read(root / "pixels.csv")
    for row in rows.values():
        require((row["mode"], row["primary"], row["depth"]) == ("hdr", "grid", "8"), "grid input")
        require(
            row["different_pixels"] == "0"
            and all(row[k] == "True" for k in ("verified", "rgb_equal", "map_equal", "hdr_equal")),
            "reference disagreement",
        )
        for key in ("map_sha256", "rgb_sha256", "hdr_sha256", "layers_sha256"):
            require(re.fullmatch("[a-f0-9]{64}", row[key]), "missing digest")
    require(len({row["rgb_sha256"] for row in rows.values()}) == 15, "duplicate image")
    return rows


def aggregate(single, parallel, audit):
    rows = verified(single, 1)
    require(rows == verified(parallel, 4), "thread-dependent results")
    extra = read(audit)
    require(rows.keys() == extra.keys(), "inconsistent input sets")
    counts = Counter()
    for name, row in rows.items():
        a = extra[name]
        size = int(a["width"]), int(a["height"])
        o = int(a["orientation"])
        require(size in {(5712, 4284), (8064, 6048)} and o in {1, 6}, "unexpected local geometry")
        w, h = size if o == 1 else size[::-1]
        require((w, h) == (int(row["width"]), int(row["height"])), "orientation mismatch")
        require(
            a["Y8_equal"] == "True"
            and (w // 2, h // 2)
            == (int(row["map_width"]), int(row["map_height"]))
            == (int(a["gain_width"]), int(a["gain_height"])),
            "gain plane mismatch",
        )
        counts[(24 if size[0] == 5712 else 48, o, w * h)] += 1
    for workers in (1, 4):
        for (mp, o, pixels), count in sorted(counts.items()):
            yield [workers, mp, o, count, count * pixels, count, count, count, count]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for arg in ["single", "parallel", "audit", "output"]:
        p.add_argument("--" + arg, required=True, type=Path)
    args = p.parse_args()
    # Complete all checks before opening the public report. Never copy input strings.
    results = list(aggregate(args.single, args.parallel, args.audit))
    with args.output.open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(
            "workers megapixels orientation photos pixels y8_exact rgb8_exact hdr16_exact across_modes".split()
        )
        out.writerows(results)


if __name__ == "__main__":
    main()
