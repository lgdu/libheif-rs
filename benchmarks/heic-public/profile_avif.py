#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare P13 with this tree in the same CPU slot, after the uninstrumented runs."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import subprocess

from corpus import WORK
from holdout import inputs
from perf import digest, require

VERSIONS = ("p13", "current")


def profile(data, report, work):
    native = work / "stack/native/lib"
    env = dict(os.environ, LD_LIBRARY_PATH=str(native), LD_BIND_NOW="1")
    require(platform.machine() == report["arch"] and len(report["cpus"]) == 2, "wrong hardware")
    os.sched_setaffinity(0, report["cpus"][:1])
    require(digest(native / "libdav1d.so.6") == report["dav1d"], "decoder changed")
    workers = {v: work / "bin" / f"avif-{v}" for v in VERSIONS}
    for exe in workers.values():
        listing = subprocess.check_output(["ldd", exe], text=True, env=env)
        match = re.search(r"libdav1d.so.6 => (\S+)", listing)
        require(match and (native / "libdav1d.so.6").samefile(match[1])
                and "libheif.so" not in listing, "wrong decoder")
    report["profile_workers"] = {v: digest(exe) for v, exe in workers.items()}
    report["stages"] = {}
    for label, path in inputs(data, False):
        if path.suffix != ".avif":
            continue
        row, = (r for r in report["rows"] if r["label"] == label and r["cpus"] == 1)
        trials = {v: [] for v in VERSIONS}
        for i in range(-3, 12):
            for v in VERSIONS if i % 2 == 0 else reversed(VERSIONS):
                cmd = [workers[v], path] + (["verify"] if i == -3 else [])
                buf = subprocess.check_output(cmd, timeout=90, env=env)
                header, rgb = buf.split(b"\n", 1)
                w, h, size, pictures, wall, cpu, codec, pixels = map(int, header.split())
                require((w, h, size) == (row["width"], row["height"], w*h*3), "RGB layout")
                require(pictures == (4 if row["grid"] else 1) and wall >= codec + pixels
                        and min(codec, pixels, cpu) > 0, "inconsistent profile")
                if i == -3:
                    require(len(rgb) == size and sha256(rgb).hexdigest() == row["rgb_sha256"],
                            f"{label} diagnostic RGB mismatch")
                elif i >= 0:
                    trials[v].append([wall, cpu, codec, pixels])
        report["stages"][label] = trials
        print(label, "single-CPU profiles verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("data", type=Path)
    parser.add_argument("--append", type=Path, required=True)
    parser.add_argument("--work", type=Path, default=WORK)
    args = parser.parse_args()
    result = json.loads(args.append.read_text())
    profile(args.data, result, args.work)
    args.append.write_text(json.dumps(result, indent=2) + "\n")
