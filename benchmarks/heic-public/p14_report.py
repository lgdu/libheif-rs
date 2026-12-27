#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile production trials and independent one-CPU AVIF diagnostics."""
import argparse
import csv
import json
from pathlib import Path
from statistics import median

from p13_report import AVIF, digest, reduce_reports
from perf import require
from profile_avif import VERSIONS


def write(output, name, fields, rows):
    with (output / f"{name}.csv").open("w", newline="") as f:
        table = csv.writer(f, lineterminator="\n")
        table.writerow(fields.split())
        table.writerows(rows)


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


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("files", type=Path, nargs=2)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    reports = [json.loads(f.read_text()) for f in args.files]
    print(reduce_reports(reports, args.output, prefix=""))
    stages(reports, args.output)
