#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build a self-contained P20 dashboard from local, checked-in CSVs."""
import argparse
from collections import Counter
import csv
import json
import math
from pathlib import Path
import re

from p20_goals import goals, require

HERE = Path(__file__).resolve().parent
DATA = HERE.parents[1] / "docs/p20/perf"
MACHINES = {("hosted", "x86_64"): "x86", ("hosted", "aarch64"): "arm",
            ("self-hosted", "aarch64"): "private"}
PANELS = (("heic-", "decode", "heic"), ("", "decode", "avif"),
          ("hdr-", "decode", "hdr"), ("hdr-", "grid-cross", "grid"))
PER_MACHINE = {"heic": 18, "avif": 8, "hdr": 34, "grid": 6, "original": 18}


def read(path):
    with path.open(encoding="utf-8") as f:
        return list(csv.DictReader(f))


def summary(row, group, rev):
    machine = MACHINES[row["runner"], row["arch"]]
    if group == "heic":
        require(row["worker"] in ("rust", "same_codec"), "HEIC stack")
        if row["worker"] == "same_codec":
            group = "original"
    hdr = group in ("hdr", "grid")
    cpus = int(row["cpus"])
    require(cpus in (1, 4 if hdr and machine == "x86" else 2), "CPU budget")
    name = row["case" if hdr else "sample"]
    require(re.fullmatch("[a-zA-Z0-9_-]+", name), name)
    pair = []
    for tag in ("reference" if hdr else "upstream", "rust"):
        nums = [float(row[f"{tag}_{k}"]) for k in ("self_ns", "kib", "ns")]
        require(all(math.isfinite(n) and n > 0 for n in nums), name)
        pair.append(nums)
    (base, rss, full), (own, peak, elapsed) = pair
    time_ok, memory_ok = goals(base, own, rss, peak)
    require([int(row[k]) for k in ("self_ok", "memory_ok", "both_ok")]
            == [time_ok, memory_ok, time_ok and memory_ok], f"{group} {name} verdict")
    require(row["self_speedup"] == f"{base/own:.6f}" and row["overall_speedup"] == f"{full/elapsed:.6f}"
            and row["saved_percent"] == f"{100*(1-peak/rss):.4f}", f"{group} {name} ratios")
    clock = row["clock" if hdr else "self_clock"]
    require(clock in ("wall", "worker-cpu", "process"), clock)
    return dict(group=group, host=machine, cpus=cpus, name=name, rev=rev,
                w=int(row["width"]), h=int(row["height"]), enc=int(row.get("encoder_cpus", "0")),
                clock=clock, src=pair[0], dst=pair[1], speed=time_ok, memory=memory_ok)


def collect(path=DATA):
    rows = []
    for prefix, table, group in PANELS:
        builds = read(path / f"{prefix}builds.csv")
        require(Counter((b["runner"], b["arch"]) for b in builds) == Counter(MACHINES.keys()), "hosts")
        rev, = {b["revision"] for b in builds}
        require(re.fullmatch("[0-9a-f]{40}", rev), rev)
        rows.extend(summary(r, group, rev) for r in read(path / f"{prefix}{table}.csv"))
    require(Counter((r["group"], r["host"]) for r in rows)
            == {(p, h): n for p, n in PER_MACHINE.items() for h in MACHINES.values()}, "panel sizes")
    require(len({(r["group"], r["host"], r["name"], r["cpus"]) for r in rows}) == len(rows),
            "duplicate score")
    return rows


def render(rows):
    template = (HERE / "p20-view.html").read_text(encoding="utf-8")
    data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace("<", "\\u003c")
    require(template.count("@P20_DATA@") == 1, "missing dataset")
    return template.replace("@P20_DATA@", data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--data", type=Path, default=DATA)
    args = parser.parse_args()
    rows = collect(args.data)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(render(rows), encoding="utf-8")
    for p in PER_MACHINE:
        group = [r for r in rows if r["group"] == p]
        print(p, sum(r["speed"] and r["memory"] for r in group), "/", len(group))


if __name__ == "__main__":
    main()
