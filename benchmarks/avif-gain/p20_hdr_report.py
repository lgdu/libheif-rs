#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the three native AVIF HDR panels and write inspectable P20 tables."""
import argparse
import csv
import json
from pathlib import Path
import re

from p20_hdr import CLOCK, CONTEXTS, CROPS, ENGINES, HERE, PUBLIC, WARMUPS, summarize, values
from p20_goals import TRIALS, require

RUNNERS = (("hosted", "x86_64", 4), ("hosted", "aarch64", 2), ("self-hosted", "aarch64", 2))
DETAIL = "width height base_depth gain_depth channels file_sha256 layers_sha256 full_sha256"
PREFIX = "runner arch case cpus encoder_cpus"
SCORES = ("clock reference_self_ns rust_self_ns self_speedup reference_kib rust_kib saved_percent "
          "reference_ns rust_ns overall_speedup solo_speedup cpu_speedup self_ok memory_ok both_ok")
LINKS = {"full_reference": {"worker", "heif", "dav1d", "aom"}, "full_rust": {"worker", "dav1d"},
         "layers_reference": {"worker", "heif", "dav1d", "aom", "avif_meter"},
         "layers_rust": {"worker", "dav1d", "avif_meter"}}
FIELDS = {
    "decode": f"{PREFIX} {DETAIL} {SCORES}",
    "grid-cross": f"{PREFIX} {DETAIL} {SCORES}",
    "builds": ("runner arch revision rustc cpus warmups trials dav1d aom libheif reference rust "
               "meter_libheif meter_dso meter_reference meter_rust"),
    "trials": f"{PREFIX} trial engine ns kib {' '.join(CLOCK)} solo_ns cpu_ns self_ns",
}


def controls():
    # Untimed output streams from the original 1.23.7 comparison. All
    # three platforms and both CPU budgets must match these byte hashes.
    with (HERE / "p20_hdr_controls.csv").open() as f:
        rows = list(csv.DictReader(f))
    expected = {(c, variant) for c in CONTEXTS for variant in
                (("single", "parallel") if c in CROPS else ("public",))}
    data = {(r["case"], r["encoder"]): r for r in rows}
    require(len(data) == len(rows) and set(data) == expected, "control set")
    for name, public in PUBLIC.items():
        require(public["sha256"] == data[name, "public"]["file_sha256"], name)
    return data


def check_build(panel, arch, parallel):
    require(panel["arch"] == arch and re.fullmatch("[0-9a-f]{40}", panel["commit"]), "revision")
    require(panel["rustc"].startswith("rustc 1.85.0 "), "compiler")
    pool = panel["pool"]
    require(len(pool) == len(set(pool)) == parallel and all(i >= 0 for i in pool), "affinity")
    require(panel["rounds"] == TRIALS and panel["warmups"] == WARMUPS, "trial schedule")
    stack = panel["links"]
    require(stack.keys() == LINKS.keys() and all(set(stack[k]) == v for k, v in LINKS.items()),
            "dependencies")
    a, b, c, d = (stack[k] for k in LINKS)
    require(len({item["dav1d"] for item in stack.values()}) == 1, "dav1d changed")
    require(a["aom"] == c["aom"] and c["avif_meter"] == d["avif_meter"], "diagnostic")
    binaries = [a["dav1d"], a["aom"], a["heif"], a["worker"], b["worker"],
                c["heif"], c["avif_meter"], c["worker"], d["worker"]]
    require(len(set(binaries)) == len(binaries)
            and all(re.fullmatch("[0-9a-f]{64}", v) for v in binaries), "binaries")
    return [panel["commit"], panel["rustc"], "+".join(map(str, pool)), WARMUPS, TRIALS, *binaries]


def panel_keys(parallel, cross):
    return {(case, n, (parallel if n == 1 else 1) if cross else n if case in CROPS else 0)
            for case in (CROPS if cross else CONTEXTS) for n in (1, parallel)}


def verify_row(row, control):
    case = row["case"]
    require(all(str(row[k]) == control[k] for k in DETAIL.split()), f"{case} pixels or file")
    require(set(row["trials"]) == set(ENGINES), case)
    for trials in row["trials"].values():
        require(len(trials) == TRIALS and all(set(t) == {"ns", "kib", *CLOCK} for t in trials),
                f"{case} trial count or fields")
        require(all(type(n) is int and n >= 0 for trial in trials for n in trial.values()),
                f"{case} negative or non-integer trial")
    return summarize(row)


def add_panel(tables, panel, runner, arch, parallel, known):
    tables["builds"].append([runner, arch, *check_build(panel, arch, parallel)])
    for cross, dest in ((False, "decode"), (True, "grid-cross")):
        items = panel["grid_cross" if cross else "rows"]
        keys = {(r["case"], r["cpus"], r["encoder_cpus"]) for r in items}
        require(len(keys) == len(items) and keys == panel_keys(parallel, cross), (runner, arch, dest))
        for row in items:
            c, n, enc = row["case"], row["cpus"], row["encoder_cpus"]
            key = [runner, arch, c, n, enc]
            result = verify_row(row, known[c, {0: "public", 1: "single", parallel: "parallel"}[enc]])
            result["saved_percent"] = f"{100 * result['saving']:.4f}"
            for k in SCORES.split():
                if k.endswith("_speedup"):
                    result[k] = f"{result[k]:.6f}"
                if k.endswith("_ok"):
                    result[k] = int(result[k])
            tables[dest].append([*key, *(row[k] for k in DETAIL.split()),
                                 *(result[k] for k in SCORES.split())])
            for engine in ENGINES:
                for i, t in enumerate(row["trials"][engine], 1):
                    clocks = values(t, c, n)
                    tables["trials"].append([*key, i, engine, t["ns"], t["kib"],
                                             *(t[k] for k in CLOCK), clocks["solo_ns"],
                                             clocks["cpu_ns"], clocks["self_ns"]])


def report(inputs, out):
    tables = {k: [] for k in FIELDS}
    known = controls()
    panels = []
    for machine, path in zip(RUNNERS, inputs, strict=True):
        panel = json.loads(path.read_text())
        require(not any(old["rows"] == panel["rows"] for old in panels), "reused trials")
        panels.append(panel)
        add_panel(tables, panel, *machine, known)
    require(len({p["commit"] for p in panels}) == 1, "different revisions")
    for component in ("dav1d", "aom"):
        require(panels[1]["links"]["full_reference"][component]
                == panels[2]["links"]["full_reference"][component], component)
    out.mkdir(parents=True, exist_ok=True)
    for name, header in FIELDS.items():
        with (out / f"hdr-{name}.csv").open("w", newline="") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow(header.split())
            for row in tables[name]:
                require(len(row) == len(header.split()), name)
                writer.writerow(row)
        if name in ("decode", "grid-cross"):
            totals = [sum(r[i] for r in tables[name]) for i in (-3, -2, -1)]
            print(f"{name} of {len(tables[name])} cases, time / RSS / both", *totals)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hosted_x86", "hosted_arm", "private_arm"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--output", type=Path, default=HERE.parents[1] / "docs/p20/perf")
    args = parser.parse_args()
    report((args.hosted_x86, args.hosted_arm, args.private_arm), args.output)
