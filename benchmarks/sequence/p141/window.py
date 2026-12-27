#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P14.1d Linux long-sequence checks. Use window.sh to prepare the inputs and binaries."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import platform
import re
import statistics
import struct
import subprocess
import time

cli = argparse.ArgumentParser(description=__doc__)
for key in ("work", "original", "rust"):
    cli.add_argument("--" + key, type=Path, required=True)
args = cli.parse_args()
if not __debug__:
    cli.error("Assertions must be enabled")
libs = {"libheif-1.23.7": args.original.resolve(), "c4ecea2": args.work.resolve() / "old/release",
        "P14.1d": args.rust.resolve()}
os.chdir(args.work)
cpu = min(os.sched_getaffinity(0))
os.sched_setaffinity(0, {cpu})
sources = {"b": 21312, "multi": 106560}


def run(cmd, provider=None):
    env = dict(os.environ)
    if provider:
        env["LD_LIBRARY_PATH"] = str(libs[provider]) + ":" + env.get("LD_LIBRARY_PATH", "")
    p = subprocess.run(cmd, capture_output=True, env=env, timeout=180)
    if p.returncode:
        raise ValueError((cmd, p.stderr.decode(errors="replace")[-1000:]))
    return p


def save(path, header, rows):
    with open(path, "w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(header.split())
        writer.writerows(rows)


def pixels(path, frame):
    cmd = ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-threads", "1"]
    if frame:
        cmd += ["-ss", "446"]
    cmd += ["-i", path, "-frames:v", "48", "-pix_fmt", "+", "-f", "rawvideo", "-"]
    data = run(cmd).stdout
    assert len(data) == 48 * 23040
    return data


def fields(p):
    return dict(re.findall(r"(\w+)=(\S+)", p.stderr.decode()))


def ffprobe(path, count):
    lines = run(["ffprobe", "-v", "error", "-ignore_editlist", "1", "-show_entries",
                 "packet=pts,dts,duration,size,pos,flags", "-of", "csv=p=0", path]).stdout.splitlines()
    data = Path(path).read_bytes()
    raw = run(["./new-probe", "packets", path]).stdout
    assert len(lines) == count
    offset = 0
    header = struct.Struct(">qQIIB")
    for i, line in enumerate(lines):
        fields = line.split(b",")
        pts, dts, duration, size, pos = map(int, fields[:5])
        p, d, ticks, length, sync = header.unpack_from(raw, offset)
        if i == 0:
            shifts = (pts - p, dts - d)
        assert (pts-p, dts-d) == shifts and (ticks, length, sync) == (duration, size, b"K" in fields[5]), i
        offset += header.size
        assert raw[offset:offset+size] == data[pos:pos+size], i
        offset += size
    assert offset == len(raw)
    return [path, count, *shifts, hashlib.sha256(raw).hexdigest()]


def interoperability():
    for name, path in libs.items():
        assert "libheif.so.1 => " + str(path) + "/" in run(["ldd", "./client"], name).stdout.decode()
    results, packets = [], []
    for stem, count in sources.items():
        flat = stem + ".mp4"
        frag = stem + ".frag.mp4"
        packets.append(ffprobe(frag, count))
        points = run(["./new-probe", "recover", frag]).stdout.decode().splitlines()
        assert Path("linear.hevc").read_bytes() == Path("restart.hevc").read_bytes()
        for row in points:
            name, frame, start, end = row.split()
            if name == "linear":
                continue
            assert int(frame) == (10704 if name == "restart" else 0)
            expected = pixels(flat, int(frame))
            assert pixels(name + ".hevc", 0) == expected
            if name == "first":
                # libheif expands video-range YUV on this path. Both C
                # clients must match FFmpeg after the same conversion.
                first = run(["ffmpeg", "-v", "error", "-i", flat, "-frames:v", "1",
                             "-vf", "scale=in_range=tv:out_range=full", "-pix_fmt", "yuv420p",
                             "-f", "rawvideo", "-"]).stdout
                assert len(first) == 23040
            results.append([stem, name, "window+ffmpeg", 48, start, end,
                            hashlib.sha256(expected).hexdigest(), "exact"])
        reference = None
        for path in [flat, frag]:
            # FFprobe packet count includes both description runs and B pictures.
            info = run(["ffprobe", "-v", "error", "-count_packets", "-show_entries",
                        "stream=nb_read_packets", "-of", "csv=p=0", path]).stdout
            assert int(info) == count, (path, info)
            for name in libs:
                raw = fields(run(["./client", path, "raw"], name))
                p = run(["./client", path, "first"], name)
                if name == "libheif-1.23.7" and path == frag:
                    assert fields(p)["end"] == raw["end"] == "2/0" and not p.stdout
                    results.append([stem, path, name, 0, "", "", "", "rejected-2/0"])
                    continue
                if reference is None:
                    reference = raw
                assert reference == raw and int(raw["count"]) == count and raw["end"] == "13/0", raw
                assert int(raw["ticks"]) == count*1000
                assert fields(p)["ticks"] == "1000" and fields(p)["end"] == "0/0" and p.stdout == first
                results.append([stem, path, name, count, "", "", raw["checksum"], "raw-exact"])
                results.append([stem, path, name, 1, "", "", hashlib.sha256(first).hexdigest(), "first-exact"])
    save("packets.csv", "path matching_packets ffprobe_minus_window_pts ffprobe_minus_window_dts transcript_sha256", packets)
    save("restart.csv", "track source reader count start end checksum result", results)


def benchmark():
    cases = []
    for stem in sources:
        for suffix in ["", ".frag"]:
            path = stem + suffix + ".mp4"
            for mode in ("open", "index", "seek"):
                for label, exe in [("c4ecea2", "old"), ("P14.1d", "new")]:
                    cases.append((path, mode, label, [f"./{exe}-probe", mode, path]))
            if suffix:
                for label, exe, mode in [("c4ecea2", "old", "retain"), ("P14.1d", "new", "retain"),
                                         ("P14.1d", "new", "window")]:
                    cases.append((path, mode, label, [f"./{exe}-probe", mode, path]))
            for provider in libs:
                if suffix and provider == "libheif-1.23.7":
                    continue
                for mode in ("first", "raw"):
                    cases.append((path, mode, provider, ["./client", path, mode]))
    rows = []
    checks = {}
    for i in range(8):
        for path, mode, label, cmd in (cases if i % 2 == 0 else reversed(cases)):
            native = cmd[0] == "./client"
            start = time.perf_counter_ns()
            p = run(["./rss", *cmd], label if native else None)
            elapsed = round((time.perf_counter_ns() - start) / 1e6, 4)
            peak = int(re.search(rb"peak_kib (\d+)", p.stderr)[1])
            if native:
                report = fields(p)
                count, digest = report["count"], report["checksum"]
                if mode == "first":
                    digest = hashlib.sha256(p.stdout).hexdigest()
                extra = [""] * 5
            else:
                count, digest, *extra = p.stdout.decode().split()
                assert len(extra) == 5
            key = (path, "retain" if mode == "window" else mode)
            assert checks.setdefault(key, (count, digest)) == (count, digest), key
            if mode != "open":
                assert int(count) == (1 if mode == "first" else sources[path.split(".")[0]])
            if i:
                rows.append([path, mode, label, i, elapsed, peak, count, digest, *extra])
        print(f"round {i}", flush=True)
    data = "count digest descriptions_or_runs buffered_bytes first_packet_end open_live_bytes peak_heap_bytes"
    save("window-raw.csv", "path mode provider trial elapsed_ms peak_kib " + data, rows)
    summary = []
    for path, mode, label, _ in cases:
        trials = [r for r in rows if r[:3] == [path, mode, label]]
        assert len(trials) == 7 and len({tuple(t[6:]) for t in trials}) == 1
        times, peaks = zip(*(t[4:6] for t in trials))
        summary.append([platform.machine(), cpu, path, mode, label, len(trials), statistics.median(times),
                        statistics.median(peaks), min(peaks), max(peaks), *trials[0][6:]])
    save("window.csv", "arch cpu path mode provider trials median_ms median_peak_kib min_kib max_kib " + data, summary)


interoperability()
benchmark()
