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


def batch_result(values, idx, n):
    """Recalculate one sample from paired layer and full-process measurements."""
    key = f"P{idx+1:02}"
    require(len(values) == 2 * TRIALS, "incomplete sample")
    batch = []
    for pos, fields in enumerate(values):
        require(fields.keys() == TRIAL_FIELDS, "unexpected trial fields")
        row = {k: v if k in ("sample", "group") else int(v) for k, v in fields.items()}
        trial, offset = divmod(pos, 2)
        require(row["group"] == ("AD", "DA")[(idx + trial) % 2][offset]
                and row["trial"] == trial + 1, "unbalanced trial order")
        require(row["sample"] == key and row["cpus"] == n, "mismatched sample")
        batch.append(row)
    dims = {k: batch[0][k] for k in ("width", "height")}
    require(min(dims.values()) > 0 and all(dims.items() <= row.items() for row in batch),
            "mismatched dimensions")
    return dict(sample=key, cpus=n, **dims, **score(batch, n)), batch


def checked(process, measured, checks, n):
    """Reconstruct medians from separate runs and verify the full-process pairings."""
    size = 2 * TRIALS
    require(checks and len(process) == len(measured) == len(checks) * size, "incomplete panel")
    output, raw = [], []
    for idx, check in enumerate(checks):
        subset = slice(idx * size, (idx + 1) * size)
        result, batch = batch_result(measured[subset], idx, n)
        require(check["name"] == result["sample"]
                and all(result[k] == int(check[k]) for k in ("width", "height")), "mismatched pixels")
        for full, row in zip(process[subset], batch, strict=True):
            require(row["sample"] == full["name"], "mismatched sample")
            require(row["trial"] == int(full["round"]) and row["group"] == full["group"]
                    and row["ns"] == int(full["ns"]) and row["peak_kib"] == int(full["peak_kib"]),
                    "mismatched process trial")
        output.append(result)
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


def verify(output):
    """Replay anonymized CSVs. The original build and pixel checks still run in collect()."""
    raw = read(output / "trials.csv")
    size = 2 * TRIALS
    samples, leftover = divmod(len(raw), 2 * size)
    require(samples and not leftover, "incomplete CPU panels")
    summaries, details = [], []
    for block, n in enumerate((1, 4)):
        rows = []
        for idx in range(samples):
            start = (block * samples + idx) * size
            result, _ = batch_result(raw[start:start+size], idx, n)
            if block:
                require(all(result[k] == details[idx][k] for k in ("sample", "width", "height")),
                        "sample changed across CPU budgets")
            rows.append(result)
        summaries.append(aggregate(rows))
        details.extend(rows)
    for name, rows in (("decode", details), ("aggregate", summaries)):
        require(read(output / (name + ".csv")) ==
                [{k: str(v) for k, v in row.items()} for row in rows], f"{name} changed")
    return summaries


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
    return verify(output)


def display(summaries):
    for r in summaries:
        print(f"{r['cpus']} CPU: {r['both_ok']}/{r['samples']} passed both, "
              f"layers {r['self_speedup_geomean']}x, RSS saved {r['saved_percent_geomean']}%, "
              f"full {r['overall_speedup_geomean']}x")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("run without -O to enable process checks")
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--work", type=Path, help="original local measurement directory")
    group.add_argument("--verify", type=Path, help="recalculate the three exported CSVs without photos")
    parser.add_argument("--output", type=Path, help="new report directory for --work")
    args = parser.parse_args()
    if bool(args.work) != bool(args.output):
        parser.error("use --work with --output or --verify alone")
    os.umask(0o077)
    display(verify(args.verify) if args.verify else collect(args.work, args.output))
