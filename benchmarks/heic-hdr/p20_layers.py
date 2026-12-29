#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Pair Apple HEIC full-display RSS with separate RGB8 and Y8 library clocks."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess
import sys
from tempfile import TemporaryFile

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parent / "heic-public"))
from audit import audit, read
from run import sha
from p20_goals import TRIALS, goals, require
from p20_heic import FIELDS
from perf import SDK_SHA256

GROUPS = {"A": "reference", "D": "rust"}
WARMUPS = 2


def account(t, n, original):
    """Layer counts include both RGB tiles (three planes) and monochrome Y8."""
    require(n in (1, 4) and all(type(t[k]) is int and t[k] >= 0 for k in FIELDS), "bad clock")
    contexts, planes = t["contexts"], t["planes"]
    require(contexts >= 2 and contexts < planes < 3 * contexts and
            (planes - contexts) % 2 == 0, "missing base or gain planes")
    require(t["requested"] == t["children"] == (contexts if original else 0), "codec threads")
    require((t["native_child_cpu_ns"] > 0) == original, "codec CPU")
    require(t["packets"] >= contexts and t["calls"] >= 12 * contexts, "missing calls")
    busy = t["native_union_ns"]
    require(0 < busy <= t["native_sum_ns"] and (n > 1 or busy == t["native_sum_ns"]), "overlap")
    solo = t["wall_ns"] - busy
    work = t["process_ns"] - t["native_api_cpu_ns"] - t["native_child_cpu_ns"]
    require(min(solo, work, t["native_api_cpu_ns"], t["caller_ns"]) > 0, "clock subtraction")
    return dict(solo_ns=solo, work_ns=work, self_ns=solo if n == 1 else work)


def score(trials, n):
    """Each row pairs independent full-process and layer trials by ordinal."""
    require(len(trials) == 2 * TRIALS, "trial count")
    result = dict(clock="wall" if n == 1 else "process")
    require(len({(t["contexts"], t["planes"]) for t in trials}) == 1, "inconsistent layers")
    for role, label in GROUPS.items():
        batch = [r for r in trials if r["group"] == role]
        require([r["trial"] for r in batch] == list(range(1, TRIALS+1)), "trial order")
        for t in batch:
            require(t["ns"] > 0 and t["peak_kib"] > 0, "empty process trial")
            for field, value in account(t, n, role == "A").items():
                require(t[field] == value, field)
        result[label+"_self_ns"] = median(r["self_ns"] for r in batch)
        result[label+"_ns"] = median(r["ns"] for r in batch)
        result[label+"_kib"] = max(r["peak_kib"] for r in batch)
    a, d = result["reference_self_ns"], result["rust_self_ns"]
    peak, rss = result["reference_kib"], result["rust_kib"]
    time, memory = goals(a, d, peak, rss)
    return dict(result, self_speedup=f"{a/d:.6f}", saved_percent=f"{100*(1-rss/peak):.4f}",
                overall_speedup=f"{result['reference_ns']/result['rust_ns']:.6f}",
                self_ok=int(time), memory_ok=int(memory), both_ok=int(time and memory))


def workers(work, upstream, sdk, meta):
    result, builds = {}, {}
    meter = work / "meter"
    arch = platform.machine()
    require(meta["arch"] == arch and meta["links"]["D"]["decoder"] == SDK_SHA256[arch],
            "expected the same official libde265-rs decoder")
    require(meta["launcher"] == sha(work / "bin/rss"), "launcher changed")
    for role, label in GROUPS.items():
        full = meta["links"][role]
        require(full["worker"] == sha(work / "bin" / label), "full worker changed")
        if role == "A":
            original = upstream / "checkout/target/libheif-bench/install/lib/libheif.so.1"
            require(sha(original) == full["container"], "reference changed")
        directory = upstream / "de265-install/lib" if role == "A" else sdk
        binary = meter / (label + "-self")
        env = dict(os.environ, LD_LIBRARY_PATH=f"{directory}:{meter}", LD_BIND_NOW="1")
        for key in ("LD_PRELOAD", "LD_AUDIT"):
            env.pop(key, None)
        output = subprocess.check_output(["ldd", binary], env=env, text=True)
        libs = dict(re.findall(r"^\s*(\S+) => (.*?) \(", output, re.M))
        for lib in ("libheic_meter.so", "libde265.so.0"):
            require(lib in libs, lib)
        require(sha(Path(libs["libde265.so.0"])) == full["decoder"], "unexpected decoder")
        require((meter / "libheic_meter.so").samefile(libs["libheic_meter.so"]), "wrong probe")
        require((meter / "libheif.so.1").samefile(libs["libheif.so.1"]) if role == "A"
                else "libheif.so.1" not in libs, "unexpected container library")
        result[role] = binary, env
        builds[label] = dict(full, probe=sha(binary))
    return result, dict(builds, meter=sha(meter / "libheic_meter.so"), metered_lib=sha(meter / "libheif.so.1"))


def layer(tool, path, n, check, original, *, pixels=False):
    binary, env = tool
    storage = os.fdopen(os.memfd_create("apple-layers"), "w+b") if pixels else TemporaryFile()
    with storage as out, path.open("rb") as src:
        p = subprocess.run([binary, str(n), "hdr" if pixels else "time"],
                           stdin=src, stdout=out, stderr=subprocess.PIPE,
                           timeout=120, check=True, env=env)
        if pixels:
            require(out.tell() == int(check["width"]) * int(check["height"]) * 13 // 4, "layer sizes")
            out.seek(0)
            require(hashlib.file_digest(out, "sha256").hexdigest() == check["layers_sha256"],
                    "meter pixels differ from full worker")
        else:
            require(out.tell() == 0, "unexpected diagnostic pixels")
    tag, *raw = p.stderr.split()
    require(tag == b"HEIC_SELF", "unexpected diagnostics")
    t = dict(zip(FIELDS, map(int, raw), strict=True))
    return dict(t, **account(t, n, original))


def write(path, rows):
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def measure(args):
    full = args.full
    audit(full)
    meta = json.loads((full / "metadata.json").read_text())
    n = len(meta["cpus"])
    require(meta["runs"] == TRIALS and meta["requested"] == meta["accepted"] == len(args.photos),
            "incomplete pixel checks or process trials")
    require(set(meta["cpus"]) <= os.sched_getaffinity(0), "CPU affinity")
    os.sched_setaffinity(0, meta["cpus"])
    programs, links = workers(args.work, args.upstream, args.sdk, meta)
    process = read(full / "trials.csv")
    checks = read(full / "pixels.csv")
    trials, results = [], []
    args.output.mkdir(parents=True, exist_ok=False)
    (args.output / "builds.json").write_text(json.dumps(links, indent=2) + "\n")
    for idx, (check, path) in enumerate(zip(checks, args.photos, strict=True)):
        name = check["name"]
        digest = sha(path)
        shape = {k: int(check[k]) for k in ("width", "height")}
        prefix = dict(sample=name, cpus=n, **shape)
        for k, program in programs.items():
            layer(program, path, n, check, k == "A", pixels=True)
        scores = [t for t in process if t["name"] == name]
        batch = []
        for rnd in range(-WARMUPS, TRIALS):
            for pos, group in enumerate(("AD", "DA")[(idx + rnd) % 2]):
                t = layer(programs[group], path, n, check, group == "A")
                if rnd < 0:
                    continue
                proc = scores[rnd * 2 + pos]
                require(proc["group"] == group and int(proc["round"]) == rnd+1, "unbalanced trial")
                batch.append(dict(prefix, trial=rnd+1, group=group, ns=int(proc["ns"]),
                                  peak_kib=int(proc["peak_kib"]), **t))
        require(digest == sha(path), "input changed")
        result = dict(prefix, **score(batch, n))
        results.append(result)
        trials.extend(batch)
        print(f"{name} layers {result['self_speedup']}x, RSS -{result['saved_percent']}%, "
              f"full {result['overall_speedup']}x, pass={result['both_ok']}", flush=True)
        write(args.output / "trials.csv", trials)
        write(args.output / "decode.csv", results)
    require(workers(args.work, args.upstream, args.sdk, meta)[1] == links, "binaries changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--photos", type=Path, nargs="+", required=True)
    for option in ("work", "full", "output", "upstream", "sdk"):
        parser.add_argument("--" + option, type=Path, required=True)
    if not __debug__:
        raise SystemExit("run without -O to enable process checks")
    os.umask(0o077)
    measure(parser.parse_args())
