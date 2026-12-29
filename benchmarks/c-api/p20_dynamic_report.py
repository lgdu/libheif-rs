#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute both dynamic-client panels from the P13 reports and diagnostic files."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re

from p20_dynamic import (
    BUCKETS, DETAILS, ENGINES, FIELDS, STAGES, TAGS, TRIALS,
    account, read, require, summarize, verify_rgb, write,
)
from release_report import ARCHES

KEY = ("arch", "codec", "source", "path", "cpus")
SIZES = [key+"_kib" for key in BUCKETS]
DIGESTS = {*ENGINES, "libde265", "dav1d", "resident", "full"} | {
    fmt+"_"+part for fmt in TAGS for part in (*ENGINES, "client", "meter")
}


def check_stages(row, data):
    """Six checkpoints per engine, in the order in which the client stops."""
    expected = [(engine, step) for engine in ENGINES for step in STAGES.values()]
    require(len(data) == len(expected), "incomplete residency snapshots")
    for snapshot, (engine, step) in zip(data, expected, strict=True):
        require(all(snapshot[k] == row[k] for k in KEY)
                and snapshot["engine"] == engine and snapshot["stage"] == step,
                "unexpected residency checkpoint")
        require(snapshot.keys() == {*KEY, *SIZES, "engine", "stage", "total_kib"}
                and all(int(snapshot[k]) >= 0 for k in SIZES)
                and min(int(snapshot[k]) for k in ("heif_kib", "anonymous_kib")) > 0
                and sum(int(snapshot[k]) for k in SIZES) == int(snapshot["total_kib"]),
                "inconsistent mapping sizes")


def check_times(idx, row, data):
    """Count and order AB/BA trials and repeat clock subtraction before taking medians."""
    fmt, cpus = row["codec"], int(row["cpus"])
    require(len(data) == TRIALS*2, "incomplete timing panel")
    fields = FIELDS + DETAILS[fmt]
    checked = []
    for step, values in enumerate(data):
        rnd, pos = divmod(step, 2)
        engine = ENGINES[(idx + rnd + pos) % 2]
        require(all(values[k] == row[k] for k in KEY)
                and values["trial"] == str(rnd+1) and values["engine"] == engine,
                "unexpected pair")
        require({k for k, v in values.items() if v != ""} ==
                {*KEY, *fields, "trial", "engine", "clock", "self_ns"}, "unexpected timing fields")
        raw = {k: int(values[k]) for k in fields}
        derived = account(raw, fmt, cpus)
        require(all(str(v) == values[k] for k, v in derived.items()), "changed clock")
        checked.append(dict(trial=rnd+1, engine=engine, **raw, **derived))
    return {k: str(v) for k, v in summarize(row, checked).items()}


def verify(arch, folder, full):
    builds = json.loads((folder / "builds.json").read_text())
    require(builds.keys() == {"arch", *DIGESTS} and builds["arch"] == arch and
            all(re.fullmatch("[0-9a-f]{64}", builds[k]) for k in DIGESTS), "invalid build record")
    require(builds["full"] == sha256(full.read_bytes()).hexdigest(), "wrong full-process table")
    require(builds["original"] != builds["rust"] and
            all(builds[f+"_original"] != builds[f+"_rust"] for f in TAGS), "identical providers")
    rows = read(full)
    verify_rgb(arch, rows)
    results, raw, stages = (read(folder / f"c-{name}.csv") for name in ("decode", "trials", "stages"))
    nr = len(ENGINES) * TRIALS
    ns = len(ENGINES) * len(STAGES)
    require(len(rows) == len(results) and len(raw) == nr * len(rows)
            and len(stages) == ns * len(rows), "unexpected panel sizes")
    for i, row in enumerate(rows):
        check_stages(row, stages[i*ns:(i+1)*ns])
        require(check_times(i, row, raw[i*nr:(i+1)*nr]) == results[i], "changed summary")
    return {"builds": [builds], "decode": results, "trials": raw, "stages": stages}


def collect(root, output, revision):
    require(re.fullmatch("[0-9a-f]{40}", revision), "expected the full project revision")
    panels = [verify(arch, root/("dynamic-"+arch), root/("reports-"+arch)/"c-rgb8.csv")
              for arch in ARCHES]
    output.mkdir(exist_ok=True, parents=True)
    for table in panels[0]:
        rows = [row for panel in panels for row in panel[table]]
        if table == "builds":
            rows = [dict(revision=revision, **r) for r in rows]
        write(output/f"c-{table}.csv", rows)
    for panel in panels:
        data = panel["decode"]
        counts = [sum(int(r[k+"_ok"]) for r in data) for k in ("self", "memory", "both")]
        print(data[0]["arch"], len(data), "cases, self/RSS/both:", *counts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory with dynamic-ARCH and reports-ARCH artifacts")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", required=True, help="full commit ID of the workflow run")
    args = parser.parse_args()
    collect(args.root, args.output, args.revision)
