#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile independent AVIF RGB8 workers, diagnostics and reusable buffer trials."""
import argparse
import csv
import json
from pathlib import Path
import re
from statistics import median

from p204_avif import HEAP, METER, PREVIOUS, REPLAY, STAGE, TRIALS

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ("pitm", "cosmos", "fox-10", "fox-8")
BINS = "dav1d previous_worker avif_worker previous_diagnostic diagnostic".split()
WORKERS = ("upstream", "previous", "rust")
STAGES = ("previous", "stage")
REPLAYS = ("fresh", "resident")
KEY = "runner arch sample cpus"
RUNNERS = (("hosted", "x86_64"), ("hosted", "aarch64"), ("self-hosted", "aarch64"))
SCORES = " ".join(f"{w}_ns {w}_kib" for w in WORKERS)
TIMERS = " ".join(f"{mode}_{name}" for mode in STAGES for name in STAGE.split())
BUFFERS = " ".join(f"{mode}_{name}" for mode in REPLAYS for name in REPLAY.split()[5:])


def require(condition, key):
    if not condition:
        raise ValueError(key)


def reference():
    with (ROOT / "docs/p19/perf/decode.csv").open() as f:
        rows = [row for row in csv.DictReader(f) if row["codec"] == "AVIF"]
    expected = {(r["arch"], r["sample"], int(r["cpus"])): r for r in rows}
    require(len(expected) == len(rows) == len(FIXTURES) * 4, "P19 AVIF control set")
    return expected


def own_time(trial, grid, cpus):
    wall = trial["wall_ns"]
    total = trial["dav1d_sum_ns"]
    busy = trial["dav1d_union_ns"]
    cpu = trial["process_ns" if grid else "caller_ns"]
    native = trial["dav1d_cpu_ns"]
    require(trial["contexts"] == (4 if grid else 1) and trial["codec_threads"] == (1 if grid else cpus),
            "wrong decoder thread budget")
    require(0 < busy <= total and busy < wall and 0 < native < cpu, "bad native time")
    require(trial["calls"] >= 6 * trial["contexts"] and trial["callbacks"] >= 0, "missing API clocks")
    require(grid and cpus > 1 or busy == total, "overlapping serial calls")
    # Only multiple tile workers can perform library work in parallel with a
    # different worker's native call. Use their combined library CPU time
    # there. The uncovered wall interval alone would miss concurrent work.
    solo, work = wall - busy, cpu - native
    return solo, work, work if grid and cpus > 1 else solo


def goals(base_self, own, ref_peak, peak):
    """End-to-end elapsed time is reported separately and cannot veto a pass."""
    require(min(base_self, own, ref_peak, peak) > 0, "non-positive score")
    return base_self >= 2 * own, 10 * peak <= 7 * ref_peak


def summarize(key, row, tables):
    grid, threads = row["grid"], row["cpus"]
    size = row["width"] * row["height"] * 3
    trials = row["trials_ns_kib"]
    require(set(trials) == set(WORKERS) and len(row["diagnostics"]) == TRIALS and
            all(len(t) == TRIALS for t in trials.values()), key)
    for i in range(TRIALS):
        score = [v for w in WORKERS for v in trials[w][i]]
        require(len(score) == 6 and all(type(x) is int and x > 0 for x in score), key)
        tables["trials"].append([*key, i+1, *score])
    require(len(row["heap"]) == 3, key)
    for i, heap in enumerate(row["heap"]):
        peak, count, scratch, rgb = [heap[field] for field in HEAP.split()]
        require(rgb == size and count > 0 and peak >= size and peak - size <= scratch <= peak, key)
        tables["allocations"].append([*key, i+1, peak, count, scratch, rgb])

    layout = None
    for i, item in enumerate(row["diagnostics"]):
        values = []
        for mode in STAGES:
            observed = [item[mode][field] for field in STAGE.split()]
            pics, wall, cpu, caller, codec, pixels = observed
            require(pics == (4 if grid else 1) and min(wall, cpu, codec, pixels) > 0, key)
            require(caller is None if mode == "previous" and threads == 1 else caller > 0, key)
            if threads == 1:
                require(wall >= codec + pixels, key)
            values.extend(observed)
        tables["stages"].append([*key, i+1, *values])
        values = []
        for mode in REPLAYS:
            observed = [item[mode][field] for field in REPLAY.split()]
            header = observed[:5]
            require(layout in (None, header), key)
            layout = header
            chroma, bits, matrix, full, page = layout
            require(bits == row["bits"] and page in (4096, 16384, 65536), key)
            require((chroma, matrix, full) == {"pitm": (1, 1, 1), "cosmos": (3, 6, 1)}
                    .get(row["label"], (1, 6, 0)), key)
            reserve, touch, write = observed[5:]
            require(write > 0 and (min(reserve, touch) > 0 if mode == "resident"
                                    else reserve == touch == 0), key)
            values.extend(observed[5:])
        tables["output"].append([*key, i+1, *layout, *values])

    def mid(mode, field):
        return median(item[mode][field] for item in row["diagnostics"])

    scores = []
    for worker in WORKERS:
        ns, kib = zip(*trials[worker], strict=True)
        scores.extend([median(ns), max(kib)])
    ref, before, rust = scores[::2]
    ref_peak, previous_peak, peak = scores[1::2]
    clock = "worker-cpu" if grid and threads > 1 else "wall"
    measured = []
    for worker in ("upstream", "rust"):
        calls = row["self"][worker]
        require(len(calls) == TRIALS, key)
        points = []
        for i, sample in enumerate(calls):
            times = own_time(sample, grid, threads)
            points.append(times)
            tables["self-trials"].append([*key, i+1, worker, *[sample[k] for k in METER.split()], *times])
        measured.append([median(v) for v in zip(*points, strict=True)])
    (base_solo, base_work, base_self), (solo, work, own) = measured
    time_ok, memory_ok = goals(base_self, own, ref_peak, peak)
    tables["decode"].append([
        *key, row["width"], row["height"], row["bits"], grid, row["rgb_sha256"], *scores,
        f"{ref/rust:.6f}", f"{100*(1-peak/ref_peak):.4f}", clock,
        base_self, own, f"{base_self/own:.6f}", f"{base_solo/solo:.6f}", f"{base_work/work:.6f}",
        int(time_ok), int(memory_ok),
        int(time_ok and memory_ok), f"{before/rust:.6f}", f"{100*(1-peak/previous_peak):.4f}"
    ])
    dav = mid("stage", "dav1d_ns")
    # The diagnostic span includes calls to the same decoder. There is no
    # meaningful single-CPU residual or upper estimate for overlapping timers.
    tables["analysis"].append([
        *key, mid("stage", "wall_ns"), dav, mid("previous", "pixels_ns"), mid("stage", "pixels_ns"),
        f"{mid('previous','pixels_ns')/mid('stage','pixels_ns'):.6f}",
        mid("fresh", "write_ns"), mid("resident", "reserve_ns"), mid("resident", "touch_ns"),
        mid("resident", "write_ns"), max(h["scratch_bytes"] for h in row["heap"]),
        f"{ref/dav:.6f}" if threads == 1 else "",
    ])


def report(inputs, out):
    expected = reference()
    fields = {
        "builds": "runner arch revision previous rustc " + " ".join(BINS)
                  + " meter_libheif meter_upstream meter_rust",
        "decode": f"{KEY} width height bits grid rgb_sha256 {SCORES} overall_speedup saved_percent "
                  "self_clock upstream_self_ns rust_self_ns self_speedup solo_speedup cpu_speedup "
                  "self_ok memory_ok both_ok vs_previous_speedup vs_previous_saved_percent",
        "trials": f"{KEY} trial {SCORES}",
        "self-trials": f"{KEY} trial worker {METER} solo_ns work_ns self_ns",
        "stages": f"{KEY} trial {TIMERS}",
        "output": f"{KEY} trial {' '.join(REPLAY.split()[:5])} {BUFFERS}",
        "allocations": f"{KEY} trial {HEAP}",
        "analysis": f"{KEY} wall_ns dav1d_ns previous_pixels_ns pixels_ns pixels_speedup "
                    "fresh_write_ns reserve_ns touch_ns resident_write_ns scratch_bytes "
                    "single_cpu_zero_other_estimate",
    }
    tables = {name: [] for name in fields}
    revision = None
    panels = []
    for (runner, arch), path in zip(RUNNERS, inputs, strict=True):
        r = json.loads(path.read_text())
        require(r["rows"] not in panels, "one measurement set reused for multiple machines")
        panels.append(r["rows"])
        require(r["arch"] == arch and len(set(r["cpus"])) == 2, path)
        require(r["previous"] == PREVIOUS and revision in (None, r["revision"]), path)
        revision = r["revision"]
        require(re.fullmatch("[a-f0-9]{40}", revision) and revision != PREVIOUS, path)
        require(r["rustc"].startswith("rustc 1.85.0 "), path)
        binaries = [r[k] for k in BINS] + [r["meter"][v] for v in ("libheif", "upstream", "rust")]
        require(all(re.fullmatch("[a-f0-9]{64}", b) for b in binaries), path)
        require(len(set(binaries)) == len(binaries), path)
        tables["builds"].append([runner, arch, revision, PREVIOUS, r["rustc"], *binaries])
        require(len(r["rows"]) == 2 * len(FIXTURES), path)
        rows = {(row["label"], row["cpus"]): row for row in r["rows"]}
        for sample in FIXTURES:
            for cpus in (1, 2):
                key = (runner, arch, sample, cpus)
                row = rows[sample, cpus]
                ref = expected[arch, sample, cpus]
                require(all(str(row[k]) == ref[k] for k in ("width", "height", "bits", "rgb_sha256")), key)
                require(row["grid"] == int(sample == "pitm"), key)
                summarize(key, row, tables)
    out.mkdir(parents=True, exist_ok=True)
    for name, header in fields.items():
        with (out / f"{name}.csv").open("w") as f:
            writer = csv.writer(f, lineterminator="\n")
            writer.writerow(header.split())
            for row in tables[name]:
                require(len(row) == len(header.split()), name)
                writer.writerow(row)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hosted_x86", "hosted_arm", "private_arm"):
        parser.add_argument(name, type=Path, help="P20 AVIF JSON")
    parser.add_argument("--output", type=Path, default=ROOT / "docs/p20/perf")
    args = parser.parse_args()
    report((args.hosted_x86, args.hosted_arm, args.private_arm), args.output)
