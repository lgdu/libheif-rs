#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Attribute the small RGB8 C client controls without changing the scored workers."""
import argparse
from collections import Counter
import csv
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import select
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from compare import TARGET, require
from p20_dynamic_build import REFERENCE, build
from release_report import read, verify_rgb
from release_rgb import TRIALS, check_providers, provider, public_inputs
from p20_goals import goals
from p20_residency import BUCKETS, ENGINES, STAGES

FIELDS = ("wall_ns process_ns caller_ns native_sum_ns native_union_ns native_api_cpu_ns").split()
DETAILS = {
    "HEIC": "child_ns calls contexts requested children packets planes".split(),
    "AVIF": "calls callbacks contexts max_threads pools children child_ns".split(),
}
TAGS = {"HEIC": b"HEIC_SELF", "AVIF": b"AVIF_LAYERS"}


def occupancy(text):
    """Classify whole mappings by backing file. No estimates of peak from snapshots."""
    parts = Counter()
    bucket = None
    for line in text.splitlines():
        if re.match(r"^[0-9a-f]+-[0-9a-f]+ ", line):
            fields = line.split(None, 5)
            leaf = fields[-1].rsplit("/", 1)[-1] if len(fields) > 5 else ""
            if leaf in ("", "[heap]", "[stack]") or leaf.startswith("[anon:"):
                bucket = "anonymous"
            elif leaf.startswith("libheif.so"):
                bucket = "heif"
            elif leaf.startswith(("libde265.so", "libdav1d.so")):
                bucket = "decoders"
            elif leaf.startswith(("libx265.so", "libaom.so")):
                bucket = "encoders"
            else:
                bucket = "other"
        elif line.startswith("Rss:"):
            require(bucket and line.endswith(" kB"), "unknown smaps format")
            parts[bucket] += int(line.split()[1])
            bucket = None
    require(parts["heif"] > 0 and parts["anonymous"] > 0, "missing residency information")
    return dict(total_kib=sum(parts.values()), **{key+"_kib": parts[key] for key in BUCKETS})


def inspect(binary, env, args):
    rows = []
    with subprocess.Popen([binary, *args], env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        try:
            for mark, stage in STAGES.items():
                require(select.select([proc.stderr], [], [], 120)[0], "stalled RSS probe")
                token = proc.stderr.read(1)
                require(token == bytes([mark]), "missing checkpoint "+stage)
                snapshot = Path(f"/proc/{proc.pid}/smaps").read_text()
                rows.append(dict(stage=stage, **occupancy(snapshot)))
                proc.stdin.write(token)
                proc.stdin.flush()
            _, message = proc.communicate(timeout=30)
            require(proc.returncode == 0 and not message, "checkpoint worker failed")
        finally:
            if proc.poll() is None:
                proc.kill()
    return rows


def account(t, fmt, n):
    count = t["contexts"]
    require(n in (1, 2) and count > 0 and all(v >= 0 for v in t.values()), "invalid counters")
    if fmt == "AVIF":
        require(t["calls"] >= 6*count and 1 <= t["max_threads"] <= n, "incomplete AV1 calls")
        require((t["pools"] == 0) == (t["max_threads"] == 1) == (t["children"] == 0)
                and t["children"] >= t["pools"], "AV1 workers")
    else:
        require(t["calls"] >= 12*count and t["packets"] >= count and t["planes"] >= 3*count,
                "incomplete HEVC calls")
        require(t["children"] == t["requested"] <= n*count, "HEVC workers")
    require((t["child_ns"] > 0) == (t["children"] > 0), "worker CPU")
    busy = t["native_union_ns"]
    parallel = count > 1 and n > 1
    require(0 < busy <= t["native_sum_ns"] and (parallel or busy == t["native_sum_ns"]),
            "unexpected codec overlap")
    elapsed = t["wall_ns"] - busy
    cpu = t["process_ns"] - t["native_api_cpu_ns"] - t["child_ns"]
    require(min(t["caller_ns"], t["native_api_cpu_ns"], elapsed, cpu) > 0, "bad clock")
    return dict(clock="process" if parallel else "wall", self_ns=cpu if parallel else elapsed)


def measure(binary, env, path, row, mode, *, verify=False):
    fmt, n = row["codec"], int(row["cpus"])
    arg = ("check-" if verify else "time-")+mode
    p = subprocess.run([binary, path, str(n), arg], env=env, timeout=120, capture_output=True, check=True)
    w, h = int(row["width"]), int(row["height"])
    if verify:
        line, raw = p.stdout.split(b"\n", 1)
        require(line == f"{w} {h} 8".encode() and len(raw) == w*h*3 and
                sha256(raw).hexdigest() == row["rgb_sha256"], "instrumented pixels differ")
    else:
        require(p.stdout.startswith(f"{w} {h} {w*h*3} ".encode()), "unexpected layout")
    msg, = [s for s in p.stderr.splitlines() if s.startswith(TAGS[fmt]+b" ")]
    t = dict(zip(FIELDS + DETAILS[fmt], map(int, msg.split()[1:]), strict=True))
    return dict(t, **account(t, fmt, n))


def summarize(row, trials):
    result = dict(row)
    for engine in ENGINES:
        group = [t for t in trials if t["engine"] == engine]
        require([t["trial"] for t in group] == list(range(1, TRIALS+1)), "missing trial")
        result[engine+"_self_ns"] = median(t["self_ns"] for t in group)
    clock, = {t["clock"] for t in trials}
    count, = {t["contexts"] for t in trials}
    a, b = (result[e+"_self_ns"] for e in ENGINES)
    peak, rss = (int(row[e+"_peak_kib"]) for e in ENGINES)
    ratio = float(row["original_median_ns"]) / float(row["rust_median_ns"])
    time, memory = goals(a, b, peak, rss)
    return dict(result, clock=clock, contexts=count, self_speedup=f"{a/b:.6f}",
                saved_percent=f"{100*(1-rss/peak):.4f}", overall_speedup=f"{ratio:.6f}",
                self_ok=int(time), memory_ok=int(memory), both_ok=int(time and memory))


def write(path, rows):
    with path.open("w", newline="") as f:
        header = dict.fromkeys(k for row in rows for k in row)
        writer = csv.DictWriter(f, header, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def execute(args, work, cpus, inputs=None, validate=verify_rgb, *, plain_c=False):
    rows = read(args.full)
    validate(platform.machine(), rows)
    if inputs is None:
        inputs = public_inputs(args)
    files = {(s, p): (f, sha) for _, s, p, f, sha, _ in inputs}
    build(work, args.rust, plain_c=plain_c)
    codecs_by_engine = {}
    resident, metered, builds = {}, {}, {}

    def env(tag, folder, library, *, executable="rgb8", meter=None):
        e, codecs = provider(folder, library, executable=executable, meter=meter,
                             sdk=args.sdk if tag == "rust" else None)
        require(codecs_by_engine.setdefault(tag, codecs) == codecs,
                "instrumentation changed the resolved decoders")
        return e

    def digest(p):
        return sha256(p.read_bytes()).hexdigest()

    for tag, library in zip(ENGINES, (REFERENCE, args.rust), strict=True):
        if plain_c:
            # Verify the full worker too. Both providers must use the same
            # C executable and only the upstream DSO should bring in C++.
            full_env = env(tag, args.work, library)
            linked = subprocess.check_output(["ldd", args.work/"rgb8"], env=full_env, text=True)
            require(("libstdc++.so." in linked) == (tag == "original"),
                    "unexpected C++ runtime in plain C comparison")
            builds["c11_client"] = digest(args.work/"rgb8")
        resident[tag] = env(tag, work, library, executable="resident")
        builds[tag] = digest(library)
        for fmt in TAGS:
            folder = work / fmt
            clock = folder / ("lib"+fmt.lower()+"_meter.so")
            probe = folder / tag / "libheif.so.1"
            metered[fmt, tag] = env(tag, folder, probe, meter=clock)
            builds[fmt+"_"+tag] = digest(probe)
            builds[fmt+"_meter"] = digest(clock)
            builds[fmt+"_client"] = digest(folder / "rgb8")
    check_providers(codecs_by_engine["original"], codecs_by_engine["rust"], args.rust, args.sdk)
    hevc, av1 = codecs_by_engine["original"]
    builds.update(libde265=digest(hevc), dav1d=digest(av1), resident=digest(work / "resident"),
                  full=digest(args.full), arch=platform.machine())
    if args.sdk:
        builds.update(libde265_rs=digest(codecs_by_engine["rust"][0]),
                      archive=digest(args.rust.with_name("libheif.a")),
                      sdk_revision=(args.sdk/"COMMIT").read_text().strip(),
                      full_trials=digest(args.full.with_name("c-full-trials.csv")))
    results, occupancy_rows, raw = [], [], []
    for idx, row in enumerate(rows):
        fmt, n = row["codec"], int(row["cpus"])
        os.sched_setaffinity(0, cpus[:n])
        path, sha = files[row["source"], row["path"]]
        require(digest(path) == sha, "changed input")
        mode = "avif-rgb8" if fmt == "AVIF" else "rgb8"
        key = {k: row[k] for k in ("arch", "codec", "source", "path", "cpus")}
        binary = work / fmt / "rgb8"
        for tag in ENGINES:
            measure(binary, metered[fmt, tag], path, row, mode, verify=True)
            snapshots = inspect(work / "resident", resident[tag], [path, str(n), "time-"+mode])
            occupancy_rows.extend(dict(key, engine=tag, **s) for s in snapshots)
        batch = []
        for rnd in range(-2, TRIALS):
            for tag in (ENGINES if (idx+rnd) % 2 == 0 else reversed(ENGINES)):
                t = measure(binary, metered[fmt, tag], path, row, mode)
                if rnd >= 0:
                    batch.append(dict(key, trial=rnd+1, engine=tag, **t))
        result = summarize(row, batch)
        print(fmt, path.name, n, "self", result["self_speedup"], "RSS saved", result["saved_percent"],
              flush=True)
        results.append(result)
        raw.extend(batch)
    args.output.mkdir(parents=True, exist_ok=False)
    for name, data in (("decode", results), ("stages", occupancy_rows), ("trials", raw)):
        write(args.output / ("c-"+name+".csv"), data)
    (args.output / "builds.json").write_text(json.dumps(builds, indent=2)+"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("full", "rust", "output"):
        parser.add_argument("--"+arg, type=Path, required=True)
    parser.add_argument("--heic", type=Path, default=TARGET/"heic-public/data")
    parser.add_argument("--avif", type=Path, default=TARGET/"avif-iso/official")
    parser.add_argument("--sdk", type=Path, help="measure the pinned HEVC decoder in this SDK")
    options = parser.parse_args()
    allowed = sorted(os.sched_getaffinity(0))
    require(len(allowed) >= 2, "two CPUs required")
    try:
        with TemporaryDirectory() as directory:
            execute(options, Path(directory).resolve(), allowed)
    finally:
        os.sched_setaffinity(0, allowed)
