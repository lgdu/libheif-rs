#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare in-memory collection queries, independently of pixel encode/decode."""

import argparse
import csv
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

import run


BENCH = run.ROOT / "target/libheif-bench"
CASES = {"single": (1, 1), "mixed": (1, 5), "linked": (1, 2), "many": (999, 1000)}


def expected(case):
    primary, top = CASES[case]
    values = [primary, top]
    for item_id in range(1, top + 1):
        # Thumbnail, alpha, depth and custom counts on the selected master.
        attached = int(case == "linked" and item_id == 2)
        values.extend((item_id, attached, attached, attached, 0))
    return values


def worker(codec):
    return run.ROOT / f"target/release/examples/{codec}-index-worker"


def measure(command, case, heap):
    fields = list(map(int, subprocess.check_output(command, text=True).split()))
    if fields[3:] != expected(case):
        raise ValueError(f"{case} index mismatch for {command[0]}")
    ns, peak, allocations = fields[:3]
    if ns <= 0 or min(peak, allocations) < 0 or (not heap and (peak or allocations)):
        raise ValueError("invalid timing or allocation counters")
    if heap and not (peak and allocations):
        raise ValueError("missing heap instrumentation")
    return ns, peak, allocations


def paired(file, iterations, reverse):
    codec = file.suffix[1:]
    case = file.stem
    order = ("rust", "reference") if reverse else ("reference", "rust")
    result = {}
    for who in order:
        for mode, repeat in (("time", iterations), ("heap", 1)):
            binary = [worker(codec), mode] if who == "rust" else [BENCH / f"index-{mode}-worker"]
            ns, peak, count = measure([*binary, file, str(repeat)], case, mode == "heap")
            if mode == "time":
                result[who + "_total_ns"] = ns
            else:
                result[who + "_peak_bytes"] = peak
                result[who + "_allocations"] = count
    return result


def summarize(samples, iterations):
    result = {}
    for who in ("reference", "rust"):
        times = [row[who + "_total_ns"] for row in samples]
        result[who + "_us"] = median(times) / iterations / 1000
        result[who + "_peak_bytes"] = max(r[who + "_peak_bytes"] for r in samples)
    base, new = result["reference_peak_bytes"], result["rust_peak_bytes"]
    result["speedup"] = result["reference_us"] / result["rust_us"]
    result["peak_reduction_fraction"] = 1 - new / base
    result["time_pass"] = result["speedup"] >= 2
    result["heap_pass"] = new * 10 <= base * 7
    result["passed"] = result["time_pass"] and result["heap_pass"]
    return result


def report(path, rows):
    with path.open("x", encoding="utf-8", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new directory for CSV reports")
    parser.add_argument("--cpu", type=int, help="pin to one available logical CPU")
    args = parser.parse_args()
    if args.cpu is not None:
        if args.cpu not in os.sched_getaffinity(0):
            parser.error("choose an available CPU")
        os.sched_setaffinity(0, {args.cpu})
    args.output.mkdir(parents=True, exist_ok=False)
    commit = run.revision()
    trials, summary = [], []
    with TemporaryDirectory() as directory:
        jobs = []
        for codec in ("heic", "avif"):
            subprocess.run([worker(codec), "generate", directory], check=True)
            jobs.extend(Path(directory) / f"{case}.{codec}" for case in CASES)
        for batch in (1, 2):
            for file in jobs if batch == 1 else reversed(jobs):
                iterations = 10 if file.stem == "many" else 1000
                key = dict(commit=commit, codec=file.suffix[1:], case=file.stem, batch=batch,
                           cpu=args.cpu, file_bytes=file.stat().st_size, iterations=iterations)
                samples = []
                for trial in range(1, 8):
                    sample = paired(file, iterations, reverse=(trial + batch) % 2 == 1)
                    trials.append(dict(**key, trial=trial, **sample))
                    samples.append(sample)
                summary.append(dict(**key, **summarize(samples, iterations)))
    report(args.output / "trials.csv", trials)
    report(args.output / "summary.csv", summary)


if __name__ == "__main__":
    main()
