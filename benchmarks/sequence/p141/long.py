#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Linux container-only measurements. One warmup, seven measured fresh processes."""
import csv
import filecmp
import os
import platform
import re
import statistics
import subprocess
import time
from pathlib import Path

work = Path(os.environ.get("P141_WORK", "target/p141")).resolve()
prefix = Path(os.environ.get("LIBHEIF_PREFIX", "target/libheif-bench/install")).resolve()
os.chdir(work)
cpu = min(os.sched_getaffinity(0))
os.sched_setaffinity(0, {cpu})
libs = {"libheif-1.23.7": prefix / "lib", "d65ffa2": work / "previous/release",
        "P14.1": work / "build/release"}


def env(provider):
    return {**os.environ, "LD_LIBRARY_PATH": str(libs[provider]) + ":" + os.environ.get("LD_LIBRARY_PATH", "")}


def run(*args, **kwargs):
    return subprocess.run(args, capture_output=True, check=True, text=True, **kwargs)


for provider, directory in libs.items():
    assert "libheif.so.1 => " + str(directory) + "/" in run("ldd", "./client", env=env(provider)).stdout

run("./interop", "long")
for track, n in [("small", 4096), ("metadata", 300000)]:
    run("./long-previous", "create", f"{track}.old", str(n))
    run("./long-build", "create", f"{track}.mp4", str(n))
    assert filecmp.cmp(f"{track}.old", f"{track}.mp4", shallow=False)

cases = []


def add(track, mode, provider, args, expect=None):
    cases.append((track, mode, provider, args, expect))


for version, exe in [("d65ffa2", "./long-previous"), ("P14.1", "./long-build")]:
    add("metadata", "create", version, [exe, "create", "/dev/null", "300000"], str(Path("metadata.mp4").stat().st_size))

for track in ["small", "metadata", "video"]:
    path = track + ".mp4"
    count, checksum = run("./long-previous", "index", path).stdout.split()
    assert int(count) == {"small": 4096, "metadata": 300000, "video": 100000}[track]
    print(track, count, checksum, flush=True)
    # Full replay of the old C implementation is quadratic. Include all
    # providers on the same prefix, and all 4,096 samples on the small file.
    if track != "small":
        for provider in libs:
            add(track, "c-first4", provider, ["./client", path, "raw", "4"])
        for version, exe in [("d65ffa2", "./long-previous"), ("P14.1", "./long-build")]:
            add(track, "index", version, [exe, "index", path], f"{count} {checksum}")
        add(track, "stream", "P14.1", ["./long-build", "stream", path], f"{count} {checksum}")
        for method in ["buffer", "fragment", "unbuffered"]:
            target = f"{track}.{method}.mp4"
            run("./long-build", method, path, target)
            add(track, method, "P14.1", ["./long-build", method, path, "/dev/null"], "")
        frag = f"{track}.fragment.mp4"
        assert filecmp.cmp(f"{track}.buffer.mp4", frag, shallow=False)
        assert filecmp.cmp(f"{track}.unbuffered.mp4", frag, shallow=False)
        add(track, "fragment-stream", "P14.1", ["./long-build", "stream", frag], f"{count} {checksum}")
        add(track, "c-fragment", "P14.1", ["./client", frag, "raw"], (count, checksum))
    for provider in libs:
        if track == "small" or provider != "d65ffa2":
            add(track, "c-full", provider, ["./client", path, "raw"], (count, checksum))

rows = []
prefixes = {}
for i in range(8):
    # Alternate iteration order to reduce bias from temperature and cache state.
    for track, mode, provider, args, expect in (cases if i % 2 == 0 else reversed(cases)):
        environment = env(provider)
        start = time.perf_counter_ns()
        p = run("./rss", *args, env=environment)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        peak = int(re.search(r"peak_kib (\d+)", p.stderr)[1])
        if args[0] == "./client":
            fields = dict(re.findall(r"(\w+)=(\S+)", p.stderr))
            if expect:
                assert fields["end"] == "13/0" and (fields["count"], fields["checksum"]) == expect, p.stderr
            else:
                assert fields["count"] == "4" and fields["end"] == "0/0", p.stderr
                assert prefixes.setdefault(track, fields) == fields
        else:
            assert p.stdout.strip() == expect
        if i:
            rows.append([track, mode, provider, i, round(elapsed, 4), peak])
    print("round", i, flush=True)

with open("long-raw.csv", "w", newline="") as out:
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow("track mode provider round elapsed_ms peak_kib".split())
    writer.writerows(rows)
with open("long.csv", "w", newline="") as out:
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow("arch cpu track mode provider trials median_ms median_peak_kib min_peak_kib max_peak_kib".split())
    for track, mode, provider, _, _ in cases:
        times, peaks = zip(*(r[-2:] for r in rows if r[:3] == [track, mode, provider]))
        assert len(peaks) == 7
        writer.writerow([platform.machine(), cpu, track, mode, provider, len(peaks),
                         statistics.median(times), statistics.median(peaks), min(peaks), max(peaks)])
