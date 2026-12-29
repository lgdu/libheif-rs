#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile P20's three Linux machines, keeping shared HEVC controls explicit."""
import argparse
import csv
import json
from pathlib import Path
import re
from statistics import median

from p13_report import LABELS
from p20_heic import FIELDS, account
from p204_report import KEY, ROOT, RUNNERS, TRIALS, goals, require
from perf import SDK_SHA256, SDK_VERSION

ROLES = ("upstream", "same_codec", "rust")
METER = ("libheif.so.1", "libheic_meter.so", "reference-self", "rust-self")
BUILDS = ("revision rustc libheif libde265 libde265_rs original_worker rust_worker "
          "meter_libheif meter_dso meter_original meter_rust")
SCORES = " ".join(f"{w}_ns {w}_kib" for w in ROLES)


def controls():
    with (ROOT / "docs/p19/perf/decode.csv").open() as f:
        records = [row for row in csv.DictReader(f) if row["codec"] == "HEIC"]
    cases = {(r["arch"], r["sample"], int(r["cpus"])): r for r in records}
    require(len(cases) == len(records) == 36, "P19 HEIC inputs")
    return cases


def build(r):
    arch = r["arch"]
    a, b, c = (r["links"][role] for role in ROLES)
    require(r["sdk"] == SDK_VERSION and c["decoder"] == SDK_SHA256[arch], "official SDK")
    require(a["decoder"] == b["decoder"] and b["worker"] == c["worker"], "different controls")
    require((r["runs"], r["warmups"], len(set(r["cpus"]))) == (TRIALS, 2, 2), "schedule")
    require(re.fullmatch("[a-f0-9]{40}", r["revision"]) and r["rustc"].startswith("rustc 1.85.0 "),
            "unexpected build")
    files = [a["container"], a["decoder"], c["decoder"], a["worker"], c["worker"]]
    files.extend(r["meter"][k] for k in METER)
    require(len(set(files)) == len(files) and all(re.fullmatch("[a-f0-9]{64}", v) for v in files),
            "unexpected or missing binary")
    return [r["revision"], r["rustc"], *files]


def summarize(row, key, tables):
    times, meters = row["trials_ns_kib"], row["self"]
    require(set(times) == set(meters) == set(ROLES), key)
    grid, cpus = row["grid"], row["cpus"]
    require(grid in (0, 1), key)
    metrics = {}
    geometry = None
    for role in ROLES:
        require(len(times[role]) == len(meters[role]) == TRIALS, key)
        pairs = times[role]
        require(all(len(p) == 2 and all(type(n) is int and n > 0 for n in p) for p in pairs), key)
        ns, kib = zip(*pairs, strict=True)
        points = []
        for i, t in enumerate(meters[role], 1):
            require(set(t) == set(FIELDS) and all(type(v) is int and v >= 0 for v in t.values()), key)
            layout = (t["contexts"], t["planes"])
            require(geometry in (layout, None), key)
            geometry = layout
            own = account(t, grid, cpus, role == "upstream")
            points.append(own)
            tables["self-trials"].append([*key, i, role, *[t[f] for f in FIELDS], *own])
        metrics[role] = (median(ns), max(kib), *map(median, zip(*points, strict=True)))
    for i in range(TRIALS):
        tables["trials"].append([*key, i+1, *[v for role in ROLES for v in times[role][i]]])
    ref, ref_peak, solo, work, baseline = metrics["upstream"]
    for worker in ("rust", "same_codec"):
        elapsed, peak, new_solo, new_work, own = metrics[worker]
        speed, memory = goals(baseline, own, ref_peak, peak)
        tables["decode"].append([
            *key, worker, row["bits"], row["width"], row["height"], row["rgb_sha256"], geometry[0],
            "worker-cpu" if cpus > 1 else "wall", baseline, own, f"{baseline/own:.6f}",
            ref_peak, peak, f"{100*(1-peak/ref_peak):.4f}", ref, elapsed, f"{ref/elapsed:.6f}",
            f"{solo/new_solo:.6f}", f"{work/new_work:.6f}", int(speed), int(memory), int(speed and memory)])


def report(inputs, out):
    fields = {
        "builds": f"runner arch {BUILDS}",
        "trials": f"{KEY} trial {SCORES}",
        "self-trials": f"{KEY} trial worker {' '.join(FIELDS)} solo_ns work_ns self_ns",
        "decode": (f"{KEY} worker bits width height rgb_sha256 contexts self_clock "
                   "upstream_self_ns rust_self_ns self_speedup upstream_kib rust_kib saved_percent "
                   "upstream_ns rust_ns overall_speedup solo_speedup cpu_speedup self_ok memory_ok both_ok"),
    }
    tables = {name: [] for name in fields}
    expected = controls()
    panels = []
    rev = None
    for (runner, arch), path in zip(RUNNERS, inputs, strict=True):
        r = json.loads(path.read_text())
        require(r["arch"] == arch and rev in (None, r["revision"]), path)
        rev = r["revision"]
        tables["builds"].append([runner, arch, *build(r)])
        require(r["rows"] not in panels, "repeated measurement set")
        panels.append(r["rows"])
        rows = {(arch, LABELS.get(row["label"], row["label"]), row["cpus"]): row for row in r["rows"]}
        require(len(rows) == len(r["rows"]) == 18, path)
        for case, control in expected.items():
            if case[0] != arch:
                continue
            row = rows[case]
            require(all(str(row[k]) == control[k] for k in ("width", "height", "bits", "rgb_sha256")), case)
            summarize(row, (runner, *case), tables)
    out.mkdir(parents=True, exist_ok=True)
    for name, header in fields.items():
        with (out / f"heic-{name}.csv").open("w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow(header.split())
            for row in tables[name]:
                require(len(row) == len(header.split()), name)
                writer.writerow(row)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hosted_x86", "hosted_arm", "private_arm"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--output", type=Path, default=ROOT / "docs/p20/perf")
    args = parser.parse_args()
    report((args.hosted_x86, args.hosted_arm, args.private_arm), args.output)
