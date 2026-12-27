#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recheck the P14.1e full C packet read regression against both P14 revisions."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import platform
import re
import resource
import statistics
import subprocess
import time


def measure(work, library, name, count):
    env = os.environ.copy()
    env["LD_LIBRARY_PATH"] = os.pathsep.join([str(library), env.get("LD_LIBRARY_PATH", "")])
    start = time.perf_counter_ns()
    p = subprocess.run(["./rss", "./client", name, "raw"], env=env, cwd=work,
                       capture_output=True, check=True, timeout=180)
    elapsed = round((time.perf_counter_ns() - start) / 1e6, 4)
    output = p.stderr.decode()
    peak = int(re.search(r"peak_kib (\d+)", output)[1])
    fields = dict(re.findall(r"(\w+)=(\S+)", output))
    if (fields["count"], fields["ticks"], fields["end"]) != (str(count), str(count * 1000), "13/0"):
        raise ValueError((name, fields))
    return elapsed, peak, fields


def diagnose(work, libs, cpu, previous, current, trials, focus=None):
    # This driver runs no other children, so the RUSAGE_CHILDREN delta
    # includes just the rss launcher and its waited-for probe. Check the
    # previous full run's digest to guard against accidental workload drift.
    with (work / "window.csv").open() as f:
        rows = [r for r in csv.DictReader(f)
                if r["provider"] in (previous, current) and r["mode"] in ("index", "seek", "raw", "first")]
    if len(rows) != 32:
        raise ValueError("Expected 32 window results")
    if focus:
        rows = [r for r in rows if [r["path"], r["mode"]] == focus]
        if len(rows) != 2 or {r["provider"] for r in rows} != {previous, current}:
            raise ValueError("Select one file and mode present in both window runs")
    data = []
    for trial in range(trials + 1):
        for row in (rows if trial % 2 == 0 else reversed(rows)):
            path, mode, key = row["path"], row["mode"], row["provider"]
            exe = "old" if key == previous else "new"
            native = mode in ("raw", "first")
            cmd = ["./client", path, mode] if native else [f"./{exe}-probe", mode, path]
            env = os.environ.copy()
            if native:
                env["LD_LIBRARY_PATH"] = os.pathsep.join([str(libs[key]), env.get("LD_LIBRARY_PATH", "")])
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            start = time.perf_counter_ns()
            p = subprocess.run(["./rss", *cmd], env=env, cwd=work, capture_output=True, check=True, timeout=180)
            wall = round((time.perf_counter_ns() - start) / 1e6, 4)
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            used = round(1000 * (after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime), 4)
            output = p.stderr.decode()
            peak = int(re.search(r"peak_kib (\d+)", output)[1])
            if native:
                fields = dict(re.findall(r"(\w+)=(\S+)", output))
                count = fields["count"]
                digest = fields["checksum"] if mode == "raw" else hashlib.sha256(p.stdout).hexdigest()
            else:
                count, digest = p.stdout.decode().split()[:2]
            if count != row["count"] or digest != row["digest"]:
                raise ValueError((path, mode, key, count, digest))
            if trial:
                data.append((platform.machine(), cpu, path, mode, key, trial, wall, used, peak, count, digest))
    with (work / ("cpu-focus.csv" if focus else "cpu.csv")).open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow("arch cpu path mode provider trial elapsed_ms cpu_ms peak_kib count digest".split())
        out.writerows(data)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("work", type=Path, help="P15 to P18 window.sh run directory with old and new builds")
    cli.add_argument("p141d", type=Path, nargs="?", help="directory containing the a946062 libheif.so.1")
    cli.add_argument("--cpu", action="store_true", help="record user plus system time for both P15 probes instead")
    versions = cli.add_mutually_exclusive_group()
    versions.add_argument("--p18", action="store_true", help="diagnose P17 versus P18 after window.sh --p18")
    versions.add_argument("--p17", action="store_true", help="diagnose P16 versus P17 after window.sh --p17")
    versions.add_argument("--p16", action="store_true", help="diagnose P15 versus P16 after window.sh --p16")
    cli.add_argument("--trials", type=int, default=7, help="number of measured rounds in CPU mode")
    cli.add_argument("--focus", nargs=2, metavar=("FILE", "MODE"),
                     help="repeat one paired scenario from window.csv and keep cpu.csv unchanged")
    args = cli.parse_args()
    recent = args.p16 or args.p17 or args.p18
    if args.focus and not (args.cpu or recent):
        cli.error("--focus requires CPU diagnostics")
    if args.trials < 1 or (args.trials != 7 and not (args.cpu or recent)):
        cli.error("use a positive trial count with --cpu, --p16, --p17 or --p18")
    if recent == (args.p141d is not None):
        cli.error("provide the a946062 library directory or use --p16, --p17 or --p18")
    work = args.work.resolve()
    previous, current = ("42705ca", "P16.4") if args.p16 else ("f47f946", "P15.7")
    if args.p18:
        previous, current = "4197282", "P18.5"
    if args.p17:
        previous, current = "cca9a34", "P17.5"
    libs = {} if recent else {"a946062": args.p141d.resolve()}
    libs.update({previous: work / "old/release", current: work / "new/release"})
    if len({(v / "libheif.so.1").resolve(strict=True) for v in libs.values()}) != len(libs):
        raise ValueError("Distinct library builds required")
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    if args.cpu or recent:
        diagnose(work, libs, cpu, previous, current, args.trials, args.focus)
        return
    cases = [(f, n, key) for f, n in [("b.mp4", 21312), ("multi.mp4", 106560)] for key in libs]
    reference = {}
    data = []
    for trial in range(8):
        for path, count, key in (cases if trial % 2 == 0 else reversed(cases)):
            ms, peak, fields = measure(work, libs[key], path, count)
            if reference.setdefault(path, fields) != fields:
                raise ValueError((path, key, fields))
            if trial:
                data.append((platform.machine(), cpu, path, key, trial, ms, peak, count,
                             fields["ticks"], fields["bytes"], fields["checksum"]))
    with (work / "raw-history.csv").open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow("arch cpu path provider trial elapsed_ms peak_kib count ticks bytes checksum".split())
        out.writerows(data)
    for path, _, key in cases:
        rows = [r for r in data if r[2:4] == (path, key)]
        print(path, key, *(statistics.median(r[i] for r in rows) for i in [5, 6]))


if __name__ == "__main__":
    main()
