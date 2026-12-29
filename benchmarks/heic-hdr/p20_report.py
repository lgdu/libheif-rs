#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check both Apple HDR runs locally. Export only timings, memory and sample ordinals."""
import argparse
import json
import os
from pathlib import Path
from statistics import geometric_mean

from p20_layers import FIELDS, GROUPS, SDK_SHA256, TRIALS, audit, read, require, score, write

TRIAL_FIELDS = {"sample", "group", "cpus", "width", "height", "trial", "ns", "peak_kib",
                "self_ns", "work_ns", "solo_ns", *FIELDS}


def checked(process, measured, checks, n):
    """Reconstruct medians from separate runs and verify the full-process pairings."""
    size = 2 * TRIALS
    require(checks and len(process) == len(measured) == len(checks) * size, "incomplete panel")
    output, raw = [], []
    for idx, check in enumerate(checks):
        key = f"P{idx+1:02}"
        require(check["name"] == key, "sample order")
        dims = {k: int(check[k]) for k in ("width", "height")}
        subset = slice(idx * size, (idx + 1) * size)
        batch = []
        for full, values in zip(process[subset], measured[subset], strict=True):
            require(values.keys() == TRIAL_FIELDS, "unexpected trial fields")
            row = {k: v if k in ("sample", "group") else int(v) for k, v in values.items()}
            require(row["sample"] == full["name"] == key and row["cpus"] == n
                    and all(row[k] == v for k, v in dims.items()), "mismatched sample")
            require(row["trial"] == int(full["round"]) and row["group"] == full["group"]
                    and row["ns"] == int(full["ns"]) and row["peak_kib"] == int(full["peak_kib"]),
                    "mismatched process trial")
            batch.append(row)
        output.append(dict(sample=key, cpus=n, **dims, **score(batch, n)))
        raw.extend(batch)
    return output, raw


def aggregate(rows):
    require(len({r["cpus"] for r in rows}) == 1, "CPU mix")
    result = dict(cpus=rows[0]["cpus"], samples=len(rows))
    for key in ("self_speedup", "saved_percent", "overall_speedup"):
        vals = [float(r[key]) for r in rows]
        result[key+"_min"] = min(vals)
        result[key+"_max"] = max(vals)
        mean = (100 * (1 - geometric_mean(1 - x/100 for x in vals)) if key == "saved_percent"
                else geometric_mean(vals))
        result[key+"_geomean"] = f"{mean:.6f}"
    for key in ("reference", "rust"):
        result[key+"_max_kib"] = max(r[key+"_kib"] for r in rows)
    for key in ("self_ok", "memory_ok", "both_ok"):
        result[key] = sum(r[key] for r in rows)
    return result


def collect(work, output):
    previous = None
    summaries, details, raw = [], [], []
    for n in (1, 4):
        full, layers = work / f"full-{n}", work / f"layers-{n}"
        audit(full)
        meta = json.loads((full / "metadata.json").read_text())
        probes = json.loads((layers / "builds.json").read_text())
        checks = read(full / "pixels.csv")
        require(len(set(meta["cpus"])) == n and meta["runs"] == TRIALS
                and meta["requested"] == meta["accepted"] == len(checks), "invalid CPU or sample count")
        require(meta["links"]["D"]["decoder"] == SDK_SHA256[meta["arch"]], "unexpected decoder")
        for role, label in GROUPS.items():
            require(meta["links"][role].items() <= probes[label].items(), "probe build mismatch")
        identity = (checks, probes, meta["driver"], meta["launcher"], meta["arch"], meta["kernel"])
        require(previous is None or previous == identity, "pixels or builds differ across CPU counts")
        previous = identity
        rows, trials = checked(read(full / "trials.csv"), read(layers / "trials.csv"), checks, n)
        require(read(layers / "decode.csv") == [{k: str(v) for k, v in row.items()} for row in rows],
                "summary changed")
        summaries.append(aggregate(rows))
        details.extend(rows)
        raw.extend(trials)
    output.mkdir(parents=True, exist_ok=False)
    write(output / "aggregate.csv", summaries)
    write(output / "decode.csv", details)
    write(output / "trials.csv", raw)
    for r in summaries:
        print(f"{r['cpus']} CPU: {r['both_ok']}/{r['samples']} passed both, "
              f"layers {r['self_speedup_geomean']}x, RSS -{r['saved_percent_geomean']}%, "
              f"full {r['overall_speedup_geomean']}x")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("run without -O to enable process checks")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    collect(args.work, args.output)
