#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run two paired batches of synthetic transparent images. Requires the release workers."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
import json
import os
from pathlib import Path
import subprocess
import sys

import run


def cases():
    for case in run.CASES:
        for fmt, size, pattern in (
            ("rgba", "129x97", "gradient"),
            ("rgba", "640x360", "gradient"),
            ("rgba", "320x240", "noise"),
            ("yuv420p10le", "640x360", "gradient"),
            ("yuv444p12le", "321x181", "gradient"),
        ):
            for lossless in (False, True):
                yield case, fmt, size, pattern, lossless, False
                if case.endswith("-decode") and fmt != "rgba":
                    yield case, fmt, size, pattern, lossless, True


def measure(job, output, batch, cpu):
    case, fmt, size, pattern, lossless, borrowed = job
    pixels = "RGBA8" if fmt == "rgba" else "alpha-borrowed" if borrowed else "alpha-planar"
    quality = "lossless" if lossless else "q80"
    name = f"{case}-{fmt}-{size}-{quality}-{pixels}-{batch}"
    dest = output / (name + ".json")
    affinity = [] if cpu is None else ["taskset", "-c", str(cpu)]
    options = ["--rgba"] if fmt == "rgba" else ["--alpha-plane", fmt]
    if borrowed:
        options.append("--borrowed")
    options += ["--lossless"] if lossless else ["--quality", "80"]
    print(name, flush=True)
    subprocess.run([*affinity, sys.executable, run.__file__, "--compare-rust", "--case", case,
                    "--synthetic", size, "--pattern", pattern, "--threads", "1", "--warmup", "2",
                    "--runs", "7", *options, "--output", dest], check=True)
    report = json.loads(dest.read_text(encoding="utf-8"))
    settings = report["settings"]
    if (settings["pixels"] != pixels or settings["lossless"] != lossless or
            settings.get("format", "rgba") != fmt or settings.get("alpha") != "straight"):
        raise RuntimeError(f"wrong alpha benchmark for {name}")
    if cpu is not None and report["system"]["cpu_affinity"] != [cpu]:
        raise RuntimeError(f"unexpected CPU for {name}")
    row = dict(name=name, commit=report["benchmark_commit"], case=case, path=pixels, cpu=cpu,
               batch=batch, format=fmt, size=size, pattern=pattern, mode=quality)
    for who, impl in (("reference", report), ("rust", report["rust"])):
        summary = impl["summary"][case]
        row[who + "_ms"] = summary["core_total_ms"]
        row[who + "_peak_bytes"] = summary["core_peak_bytes"]
    row.update(report["comparison"][case])
    sample, = report["measurements"][case]
    if case.endswith("-encode"):
        score = sample["reconstruction"]
        row["file_bytes"] = score["file_bytes"]
        for key in ("color", "alpha"):
            channel = score[key if key in score else "rgb"]
            for item in ("psnr_db", "ssim", "exact", "max_abs_error"):
                row[key + "_" + item] = channel[item]
    row["warnings"] = " | ".join(report["warnings"])
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new directory for JSON and CSV")
    parser.add_argument("--cpus", help="one or more available CPU numbers, separated by commas")
    args = parser.parse_args()
    cpus = [None]
    if args.cpus is not None:
        try:
            cpus = [int(token) for token in args.cpus.split(",")]
        except ValueError:
            parser.error("invalid CPU list")
        if len(cpus) != len(set(cpus)) or not set(cpus) <= os.sched_getaffinity(0):
            parser.error("choose distinct CPUs allowed by the current affinity")
    args.output.mkdir(parents=True, exist_ok=False)
    # Bind each operation to the same CPU in both batches, including the
    # owned and borrowed reads of a given image. Reverse each lane on repeat.
    lanes = {cpu: [] for cpu in cpus}
    for job in cases():
        cpu = cpus[run.CASES.index(job[0]) % len(cpus)]
        lanes[cpu].append(job)

    def lane(cpu, jobs, batch):
        return [measure(job, args.output, batch, cpu) for job in jobs]

    rows = []
    with ThreadPoolExecutor(max_workers=len(cpus)) as pool:
        for batch in (1, 2):
            futures = [pool.submit(lane, cpu, jobs if batch == 1 else jobs[::-1], batch)
                       for cpu, jobs in lanes.items()]
            rows.extend(row for future in futures for row in future.result())
    with (args.output / "summary.csv").open("x", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(dict.fromkeys(k for row in rows for k in row)))
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
