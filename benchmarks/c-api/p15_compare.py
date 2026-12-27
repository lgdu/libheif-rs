#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Join the base and plugin passes by their upstream source coordinates."""
import argparse
import collections
import csv
from pathlib import Path

from p142_sections import reconcile

ROOT = Path(__file__).resolve().parents[2]


def unique(path, expected):
    with path.open() as f:
        rows = list(csv.DictReader(f))
    keys = {(r["suite"], r["source"]): r for r in rows}
    if len(keys) != len(rows) or len(rows) != expected:
        raise ValueError((path, expected, len(rows), len(keys)))
    return keys


def write(path, fields, rows):
    with path.open("w") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(fields.split())
        w.writerows(rows)


def check(base, plugins, output):
    def historical(name, count):
        return unique(ROOT / f"docs/p142-{name}.csv", count)
    old = historical("cases", 303)
    old_plugins = historical("conditional", 25)
    old.update(old_plugins)
    gaps = historical("gaps", 98)
    full = unique(base / "p142-cases.csv", 303)
    extra = unique(plugins / "p142-cases.csv", 25)
    if old.keys() != full.keys() or old_plugins.keys() != extra.keys():
        raise ValueError("Upstream program inventory changed")
    records = []
    for key, row in full.items():
        tested = extra.get(key, row)
        if tested["case"] != row["case"] or row["case"] != old[key]["case"]:
            raise ValueError(f"Case name changed at {key}")
        before = old[key]["rust"]
        if (before == "fail") != (key in gaps):
            raise ValueError(f"Inconsistent P14 baseline at {key}")
        if tested["original"] != "pass" or tested["rust"] != "pass":
            raise ValueError(f"Missing paired pass at {key}: {tested}")
        records.append([*key, row["case"], before, gaps.get(key, {}).get("category", ""),
                        row["original"], row["rust"], "modules" if key in extra else "default",
                        tested["original"], tested["rust"]])
    branches = reconcile(base, plugins)
    if any(r[-1] != "pass" for r in branches):
        raise ValueError("Check branch coverage before promoting a whole program")
    output.mkdir(exist_ok=True, parents=True)
    write(output / "cases.csv", "suite source case prior category base_original base_rust mode original rust", records)
    write(output / "sections.csv", "suite source original_runs rust_runs original_pass rust_pass rust_fail result", branches)
    print(len(records), "unique public cases,", len(branches), "branches")
    print(collections.Counter(r[4] or "already passed" for r in records))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("base", "plugins", "output"):
        parser.add_argument("--" + arg, type=Path, required=True)
    check(**vars(parser.parse_args()))
