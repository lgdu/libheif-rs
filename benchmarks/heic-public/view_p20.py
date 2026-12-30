#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build a self-contained P20 dashboard from local, checked-in CSVs."""
import argparse
from collections import Counter
import csv
import json
import math
from pathlib import Path
import re

from p20_goals import goals, require
from p20_residency import ENGINES, STAGES, check_stages
from perf import SDK_SHA256

HERE = Path(__file__).resolve().parent
DATA = HERE.parents[1] / "docs/p20/perf"
MACHINES = {("hosted", "x86_64"): "x86", ("hosted", "aarch64"): "arm",
            ("self-hosted", "aarch64"): "private"}
PANELS = (("heic-", "decode", "heic"), ("", "decode", "avif"),
          ("hdr-", "decode", "hdr"), ("hdr-", "grid-cross", "grid"))
PER_MACHINE = {"heic": 18, "avif": 8, "hdr": 34, "grid": 6, "original": 18}


def read(path):
    with path.open(encoding="utf-8") as f:
        return list(csv.DictReader(f))


def summary(row, group, rev):
    machine = "local" if group == "apple" else MACHINES[row["runner"], row["arch"]]
    if group == "heic":
        require(row["worker"] in ("rust", "same_codec"), "HEIC stack")
        if row["worker"] == "same_codec":
            group = "original"
    hdr = group in ("hdr", "grid", "apple")
    cpus = int(row["cpus"])
    require(cpus in (1, 4 if hdr and machine in ("x86", "local") else 2), "CPU budget")
    name = row["case" if group in ("hdr", "grid") else "sample"]
    require(re.fullmatch("[a-zA-Z0-9_.-]+", name), name)
    pair = []
    for tag in ("reference" if hdr else "upstream", "rust"):
        nums = [float(row[f"{tag}_{k}"]) for k in ("self_ns", "kib", "ns")]
        require(all(math.isfinite(n) and n > 0 for n in nums), name)
        pair.append(nums)
    (base, rss, full), (own, peak, elapsed) = pair
    time_ok, memory_ok = goals(base, own, rss, peak)
    require([int(row[k]) for k in ("self_ok", "memory_ok", "both_ok")]
            == [time_ok, memory_ok, time_ok and memory_ok], f"{group} {name} verdict")
    require(row["self_speedup"] == f"{base/own:.6f}" and row["overall_speedup"] == f"{full/elapsed:.6f}"
            and row["saved_percent"] == f"{100*(1-peak/rss):.4f}", f"{group} {name} ratios")
    clock = row["clock" if hdr else "self_clock"]
    require(clock in ("wall", "worker-cpu", "process"), clock)
    return dict(group=group, host=machine, cpus=cpus, name=name, rev=rev,
                w=int(row["width"]), h=int(row["height"]), enc=int(row.get("encoder_cpus", "0")),
                clock=clock, src=pair[0], dst=pair[1], speed=time_ok, memory=memory_ok)


def clients(path, prefix="c"):
    images = prefix.endswith("-images")
    plain = prefix.startswith("sdk-c11")
    label = {"sdk-images": "installed", "sdk-c11": "smallc", "sdk-c11-images": "plain"}.get(prefix, prefix)
    builds = read(path/f"{prefix}-builds.csv")
    rev, = {r["revision"] for r in builds}
    require(re.fullmatch("[0-9a-f]{40}", rev), "C revision")
    require(sorted(r["arch"] for r in builds) == ["aarch64", "x86_64"], "C platforms")
    for build in builds:
        if prefix != "c":
            require(build["sdk_revision"] == rev and build["libde265_rs"] ==
                    SDK_SHA256[build["arch"]] != build["libde265"], "SDK decoder")
            require(("c11_client" in build) == plain, "unexpected SDK client")
        else:
            require("libde265_rs" not in build, "unexpected SDK in native control")
    rows = []
    controls = {}
    if images:
        for codec in ("HEIC", "AVIF"):
            source = read(path / ("heic-decode.csv" if codec == "HEIC" else "decode.csv"))
            for r in source:
                if r["runner"] == "hosted" and r.get("worker", "rust") == "rust":
                    controls[codec, r["arch"], r["cpus"], r["sample"]] = r
        require(len(controls) == 52, "incomplete Rust RGB8 panel")
    records = read(path/f"{prefix}-decode.csv")
    if plain:
        other = prefix.replace("-c11", "")
        peers = read(path/f"{other}-builds.csv")
        for a, b in zip(builds, peers, strict=True):
            require(all(a[k] == b[k] for k in
                        ("arch", "rust", "original", "dav1d", "archive", "libde265", "libde265_rs")),
                    "C11 and C++ providers differ")
        for a, b in zip(records, read(path/f"{other}-decode.csv"), strict=True):
            require(all(a[k] == b[k] for k in
                        ("arch", "codec", "source", "path", "cpus", "width", "height", "rgb_sha256")),
                    "C11 and C++ inputs or pixels differ")
    stages = read(path/f"{prefix}-stages.csv")
    step = len(ENGINES)*len(STAGES)
    require(len(stages) == len(records)*step, "C residency panel")
    for i, record in enumerate(records):
        row = dict(record, runner="hosted", sample=Path(record["path"]).name,
                   self_clock=record["clock"])
        for k, tag in (("original", "upstream"), ("rust", "rust")):
            for field, src in (("self_ns", "self_ns"), ("kib", "peak_kib"), ("ns", "median_ns")):
                row[tag+"_"+field] = record[k+"_"+src]
        if images:
            ref = controls.pop(tuple(record[k] for k in ("codec", "arch", "cpus", "path")), None)
            require(ref and record["source"] == "P20" and
                    all(ref[k] == record[k] for k in ("width", "height", "rgb_sha256")),
                    "SDK and Rust RGB8 inputs or pixels differ")
        group = label+"-"+record["codec"].lower()
        snapshots = check_stages(record, stages[i*step:(i+1)*step])
        rows.append(dict(summary(row, group, rev), snapshots=snapshots))
    if images:
        require(not controls, "missing SDK RGB8 measurements")
    else:
        require(Counter((r["group"], r["host"], r["cpus"]) for r in rows) ==
                {(label+"-"+g, h, n): 4 for g in ("heic", "avif") for h in ("x86", "arm") for n in (1, 2)},
                "C scores")
    return rows


def local_photos(path, rev):
    require(re.fullmatch("[0-9a-f]{40}", rev), "Apple revision")
    rows = []
    sizes = {}
    for r in read(path):
        require(re.fullmatch("P[0-9]{2,}", r["sample"]), "only anonymous photo numbers")
        row = summary(r, "apple", rev)
        size = (row["w"], row["h"])
        require(min(size) > 0 and sizes.setdefault(row["name"], size) == size, "Apple dimensions")
        require(row["clock"] == ("wall" if row["cpus"] == 1 else "process"), "Apple clock")
        rows.append(row)
    require(rows and Counter((r["name"], r["cpus"]) for r in rows) ==
            {(name, n): 1 for name in sizes for n in (1, 4)}, "incomplete Apple pairs")
    return rows


def check_heic_pairs(records):
    """Two Rust decoder choices must refer to one measured libheif baseline."""
    pairs = {}
    for row in records:
        case = tuple(row[k] for k in ("runner", "arch", "sample", "cpus"))
        pair = pairs.setdefault(case, {})
        worker = row["worker"]
        require(worker in ("rust", "same_codec") and worker not in pair, "duplicate HEIC worker")
        pair[worker] = row
    shared = ("bits", "width", "height", "rgb_sha256", "contexts", "self_clock",
              "upstream_self_ns", "upstream_kib", "upstream_ns")
    for case, pair in pairs.items():
        require(len(pair) == 2, f"missing HEIC control for {case}")
        for field in shared:
            require(pair["rust"][field] == pair["same_codec"][field],
                    f"different HEIC {field} for {case}")


def collect(path=DATA, photos=None, revision=None):
    rows = []
    for prefix, table, group in PANELS:
        builds = read(path / f"{prefix}builds.csv")
        require(Counter((b["runner"], b["arch"]) for b in builds) == Counter(MACHINES.keys()), "hosts")
        rev, = {b["revision"] for b in builds}
        require(re.fullmatch("[0-9a-f]{40}", rev), rev)
        records = read(path / f"{prefix}{table}.csv")
        if group == "heic":
            check_heic_pairs(records)
        rows.extend(summary(r, group, rev) for r in records)
    require(Counter((r["group"], r["host"]) for r in rows)
            == {(p, h): n for p, n in PER_MACHINE.items() for h in MACHINES.values()}, "panel sizes")
    rows.extend(clients(path))
    for prefix in ("sdk", "sdk-images", "sdk-c11", "sdk-c11-images"):
        if (path/f"{prefix}-builds.csv").exists() or (path/f"{prefix}-decode.csv").exists():
            rows.extend(clients(path, prefix))
    if photos is not None:
        rows.extend(local_photos(photos, revision or ""))
    require(len({(r["group"], r["host"], r["name"], r["cpus"]) for r in rows}) == len(rows),
            "duplicate score")
    return rows


def render(rows):
    template = (HERE / "p20-view.html").read_text(encoding="utf-8")
    data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace("<", "\\u003c")
    require(template.count("@P20_DATA@") == 1, "missing dataset")
    return template.replace("@P20_DATA@", data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--data", type=Path, default=DATA)
    parser.add_argument("--photos", type=Path, help="optional local heic-hdr report/decode.csv")
    parser.add_argument("--photo-revision", help="full commit ID used for the local Apple panel")
    args = parser.parse_args()
    rows = collect(args.data, args.photos, args.photo_revision)
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(render(rows), encoding="utf-8")
    for p in dict.fromkeys(r["group"] for r in rows):
        group = [r for r in rows if r["group"] == p]
        print(p, sum(r["speed"] and r["memory"] for r in group), "/", len(group))


if __name__ == "__main__":
    main()
