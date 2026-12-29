#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Separate HEIC adapter CPU and wall time from two unmodified HEVC decoders."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryFile

from holdout import FILES
from perf import ORDER, STACK, digest, inputs, require, workers

FIELDS = ("wall_ns process_ns caller_ns native_sum_ns native_union_ns native_api_cpu_ns "
          "native_child_cpu_ns calls contexts requested children packets planes").split()
PHOTOS = {
    "P01.heic": ("keeratita/heic-converter", "e66f537c85b825d9e48e8e7e6b009a8905d76b54",
                 "89fb47c50bd9d283bd316fc32e600f71b6efd6c49418693482f0c149265cfe2a"),
    "P09.heic": ("LingXiFox/LingXiStyle", "cbe998b8ec9378acac987089e9db3a56fe276cc2",
                 "7edf1625cc05836dadb1749ad92860abc04ebb21e4848d587cf39cf345c5c2db")
}


def extras(data, download=False):
    for name, (repo, blob, expected) in PHOTOS.items():
        path = data / name
        if download:
            subprocess.run(["curl", "--retry", "3", "-fsSL", "--proto", "=https",
                            "-H", "Accept: application/vnd.github.raw+json",
                            f"https://api.github.com/repos/{repo}/git/blobs/{blob}", "-o", path], check=True)
        require(digest(path) == expected, "unexpected public photo")
        yield path
    for label in ("extra-3", "extra-4"):
        relative, expected = FILES[label]
        path = data / Path(relative).name
        if download:
            subprocess.run(["curl", "--retry", "3", "-fsSL", "--proto", "=https",
                            "https://raw.githubusercontent.com/" + relative, "-o", path], check=True)
        require(digest(path) == expected, label)
        yield path


def account(t, grid, cpus, upstream):
    """For parallel grids include simultaneous conversion on other workers."""
    wall, busy, total = t["wall_ns"], t["native_union_ns"], t["native_sum_ns"]
    contexts = t["contexts"]
    require(contexts >= 1 and (grid or contexts == 1), "missing decoder")
    require(t["requested"] == t["children"] == (contexts if upstream else 0),
            "unaccounted HEVC workers")
    require(t["packets"] >= contexts and t["planes"] >= contexts * 3 and
            t["calls"] >= contexts * 12, "incomplete API measurements")
    require(cpus in (1, 2) and (grid or cpus == 1), "invalid HEIC budget")
    require(0 < busy <= total and busy < wall, "bad native intervals")
    require(total == busy or (grid and cpus == 2), "overlapping serial calls")
    child = t["native_child_cpu_ns"]
    require(child > 0 if upstream else child == 0, "unexpected HEVC thread CPU")
    native = child + t["native_api_cpu_ns"]
    require(0 < t["native_api_cpu_ns"] <= native < t["process_ns"], "bad CPU accounting")
    solo, work = wall - busy, t["process_ns"] - native
    return solo, work, work if cpus == 2 else solo


def measured_workers(meter, native, sdk, heif, report):
    tools, hashes = workers(native, sdk, heif)
    require(hashes == report["links"], "score workers changed")
    observed = {}
    for role, (_, original) in tools.items():
        upstream = role == "upstream"
        binary = meter / ("reference-self" if upstream else "rust-self")
        env = dict(original, LD_LIBRARY_PATH=f"{meter}:{original['LD_LIBRARY_PATH']}")
        listing = subprocess.check_output(["ldd", binary], env=env, text=True)
        require("not found" not in listing and listing.index("libheic_meter.so") < listing.index("libc.so.6"),
                "the HEVC clock must see worker creation")
        libs = dict(re.findall(r"^\s*(\S+) => (.*?) \(", listing, re.M))
        require((meter / "libheic_meter.so").samefile(libs["libheic_meter.so"]), "missing diagnostic clock")
        require(digest(Path(libs["libde265.so.0"])) == hashes[role]["decoder"], "different HEVC decoder")
        require((meter / "libheif.so.1").samefile(libs["libheif.so.1"]) if upstream else
                "libheif.so.1" not in libs, "unexpected container library")
        observed[role] = binary, env
    return observed


def sample(tool, path, row, upstream, verify=False):
    binary, env = tool
    width, height, cpus = row["width"], row["height"], row["cpus"]
    mode = ("check-rgb8" if upstream else "rgb8") if verify else "time-rgb8"
    with TemporaryFile() as f:
        status = subprocess.run([binary, path, str(cpus), mode], env=env, check=True,
                                stdout=f, stderr=subprocess.PIPE, timeout=120)
        f.seek(0)
        if verify:
            require(f.readline() == f"{width} {height} 8\n".encode(), "diagnostic RGB layout")
            h = sha256()
            while block := f.read(1 << 20):
                h.update(block)
            require(h.hexdigest() == row["rgb_sha256"], "diagnostic pixels differ")
        else:
            require(f.read(128).startswith(f"{width} {height} {width*height*3} ".encode()),
                    "diagnostic size")
    clock, = [s for s in status.stderr.splitlines() if s.startswith(b"HEIC_SELF ")]
    result = dict(zip(FIELDS, map(int, clock.split()[1:]), strict=True))
    account(result, row["grid"], cpus, upstream)
    return result


def measure(args):
    report = json.loads(args.score.read_text())
    cpus = report["cpus"]
    require(len(set(cpus)) == 2 and report["runs"] == 12 and report["warmups"] == 2, "wrong schedule")
    tools = measured_workers(args.meter, STACK / "native/lib", STACK / "sdk/de265/lib",
                             STACK / "native/lib", report)
    report["meter"] = {p: digest(args.meter / p) for p in (
        "reference-self", "rust-self", "libheif.so.1", "libheic_meter.so")}
    paths = dict(inputs(args))
    require(len(paths) == 10 and len(report["rows"]) == 18, "incomplete HEIC panel")
    original = os.sched_getaffinity(0)
    try:
        for row in report["rows"]:
            path = paths[row["label"]]
            os.sched_setaffinity(0, cpus[:row["cpus"]])
            for key, tool in tools.items():
                sample(tool, path, row, key == "upstream", verify=True)
            runs = {key: [] for key in tools}
            for i, order in enumerate((ORDER[-1], ORDER[0], *ORDER[::-1], *ORDER[::-1])):
                for key in order:
                    observed = sample(tools[key], path, row, key == "upstream")
                    if i >= 2:
                        runs[key].append(observed)
            row["self"] = runs
            print(row["label"], row["cpus"], "HEIC adapter measurements verified", flush=True)
    finally:
        os.sched_setaffinity(0, original)
    report["revision"] = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    report["rustc"] = subprocess.check_output(["rustc", "-V"], text=True).strip()
    # Only architecture, clocking parameters, anonymous hashes and counters
    # are needed to reproduce the scores.
    for field in ("cpu", "kernel", "date"):
        report.pop(field, None)
    args.output.write_text(json.dumps(report, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("data", "meter", "score", "output"):
        parser.add_argument("--" + option, type=Path, required=True)
    args = parser.parse_args()
    args.extra = list(extras(args.data))
    args.download = False
    measure(args)
