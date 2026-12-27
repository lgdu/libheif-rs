#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile production trials and independent one- and two-CPU AVIF diagnostics."""
import argparse
import csv
import json
from pathlib import Path
from statistics import median

from p13_report import AVIF, LABELS, digest, reduce_reports
from perf import require
from profile_avif import VERSIONS


def write(output, name, fields, rows):
    with (output / f"{name}.csv").open("w", newline="") as f:
        table = csv.writer(f, lineterminator="\n")
        table.writerow(fields.split())
        table.writerows(rows)


def sensitivity(reports, output):
    """Leave out one paired trial at a time. Never change the official 12-run scores."""
    checks = []
    for r in sorted(reports, key=lambda a: a["arch"]):
        for row in r["rows"]:
            name = row["label"]
            trials = row["trials_ns_kib"]
            ref = trials["upstream"]
            for worker, values in trials.items():
                if worker == "upstream":
                    continue
                require(len(ref) == len(values) == 12, "incomplete pair")
                codec = ("AVIF" if name in AVIF else "HEIC") if worker == "rust" else "HEIC-control"
                speed, saved = [], []
                for i in range(12):
                    x = ref[:i] + ref[i+1:]
                    y = values[:i] + values[i+1:]
                    speed.append(median(t for t, _ in x) / median(t for t, _ in y))
                    saved.append(100 * (1 - max(m for _, m in y) / max(m for _, m in x)))
                checks.append([r["arch"], codec, LABELS.get(name, name), row["cpus"],
                               f"{min(speed):.5f}", f"{max(speed):.5f}",
                               f"{min(saved):.4f}", f"{max(saved):.4f}"])
    write(output, "sensitivity", "arch codec sample cpus min_speedup max_speedup "
          "min_saved_percent max_saved_percent", checks)


def stages(reports, output):
    raw, summary, builds = [], [], []
    for r in sorted(reports, key=lambda a: a["arch"]):
        require(set(r["stages"]) == AVIF and set(r["profile_workers"]) == set(VERSIONS),
                "incomplete diagnostics")
        links = r["links"]
        hashes = [links["upstream"]["container"], links["upstream"]["decoder"], links["rust"]["decoder"],
                  r["dav1d"], links["upstream"]["worker"], links["rust"]["worker"], r["avif_worker"],
                  *(r["profile_workers"][v] for v in VERSIONS)]
        require(all(map(digest, hashes)) and len(set(hashes[-3:])) == 3, "wrong diagnostic workers")
        builds.append([r["commit"], r["arch"], r["date"], r["sdk"], *hashes])
        ref = {row["label"]: median(t for t, _ in row["trials_ns_kib"]["upstream"])
               for row in r["rows"] if row["cpus"] == 1}
        for label, samples in sorted(r["stages"].items()):
            require(set(samples) == set(VERSIONS), "incomplete pair")
            for v in VERSIONS:
                key = [r["arch"], label, v]
                require(len(samples[v]) == 12, "expected 12 profiles")
                values = []
                for i, (wall, cpu, codec, pixels) in enumerate(samples[v], 1):
                    other = wall - codec - pixels
                    require(min(wall, cpu, codec, pixels) > 0 and other >= 0, "inconsistent timers")
                    raw.append([*key, i, wall, cpu, codec, pixels, other])
                    values.append((wall, codec, pixels, other, 100*codec/wall))
                wall, codec, pixels, other, share = map(median, zip(*values))
                summary.append([*key, wall, codec, pixels, other, f"{share:.3f}", ref[label],
                                f"{ref[label]/codec:.4f}"])
    write(output, "builds", "commit arch date sdk upstream_heif upstream_de265 rust_de265 dav1d "
          "reference_worker heic_rust_worker avif_worker p13_profile current_profile", builds)
    write(output, "stages-raw", "arch sample version trial wall_ns cpu_ns dav1d_ns pixels_ns other_ns", raw)
    write(output, "stages", "arch sample version wall_ns dav1d_ns pixels_ns other_ns dav1d_percent "
          "upstream_ns upstream_over_dav1d", summary)


def parallel(reports, output):
    """Separate CPU consumption from overlapping decoder and render spans."""
    summary, trials = [], []
    for report in sorted(reports, key=lambda r: r["arch"]):
        require(set(report["parallel"]) == AVIF, "missing dual CPU profiles")
        for label, values in sorted(report["parallel"].items()):
            require(len(values) == 12, "expected 12 parallel profiles")
            rows = []
            for i, (wall, cpu, caller, codec, pixels) in enumerate(values, 1):
                require(0 < caller <= cpu and min(wall, codec, pixels) > 0, "bad parallel timing")
                row = [wall, cpu, caller, cpu - caller, codec, pixels, cpu / wall]
                rows.append(row)
                trials.append([report["arch"], label, i, *row])
            summary.append([report["arch"], label, *map(median, zip(*rows))])
    fields = "wall_ns cpu_ns caller_ns helpers_ns dav1d_sum_ns pixels_sum_ns cpu_over_wall"
    write(output, "parallel", "arch sample " + fields, summary)
    write(output, "parallel-raw", "arch sample trial " + fields, trials)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("files", type=Path, nargs=2)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    reports = [json.loads(f.read_text()) for f in args.files]
    print(reduce_reports(reports, args.output, prefix=""))
    stages(reports, args.output)
    sensitivity(reports, args.output)
    if any("parallel" in r for r in reports):
        parallel(reports, args.output)
