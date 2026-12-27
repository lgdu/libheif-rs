#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile P13.11 timing samples without publishing input bytes or runner identifiers."""
import argparse
import csv
from hashlib import sha256
import json
from pathlib import Path
import re
from statistics import geometric_mean, median

from holdout import FILES
from perf import FIXTURES, SDK_SHA256, SDK_VERSION, require

AVIF = {k for k, (p, _) in FILES.items() if p.endswith(".avif")}
HOLDOUT = {"extra-3", "extra-4", "pitm"}
SINGLE = {k for k, _ in FIXTURES[:2]}
INPUTS = {k for k, _ in FIXTURES} | {"extra-1", "extra-2"} | set(FILES)
LABELS = {"extra-1": "phone-24mp", "extra-2": "phone-48mp",
          "extra-3": "pug", "extra-4": "image_large"}
FIELDS = ("arch,panel,codec,sample,cpus,bits,width,height,rgb_sha256,upstream_ns,upstream_kib,"
          "rust_ns,rust_kib,speedup,saved_percent,time_ok,memory_ok,both_ok").split(",")


def digest(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value)


def reduce_reports(reports, output, prefix="p13-"):
    require(len(reports) == 2 and {r["arch"] for r in reports} == SDK_SHA256.keys(), "both architectures")
    require(len({r["commit"] for r in reports}) == 1 and re.fullmatch("[a-f0-9]{40}", reports[0]["commit"]),
            "commit mismatch")
    panels = {"HEIC": [], "HEIC-control": [], "AVIF": []}
    hashes, samples, summary = {}, [], []
    for r in sorted(reports, key=lambda x: x["arch"]):
        arch = r["arch"]
        require(r["sdk"] == SDK_VERSION and r["links"]["rust"]["decoder"] == SDK_SHA256[arch] and
                r["links"]["upstream"]["decoder"] == r["links"]["same_codec"]["decoder"] and
                digest(r["dav1d"]) and len(set(r["cpus"])) == 2 and (r["warmups"], r["runs"]) == (2, 12),
                "unverified configuration")
        keys = {(label, n) for label in INPUTS for n in ((1,) if label in SINGLE else (1, 2))}
        require(len(keys) == len(r["rows"]) == 26, "missing measurements")
        for row in r["rows"]:
            name, threads = row["label"], row["cpus"]
            require((name, threads) in keys, "missing or duplicate input")
            keys.remove((name, threads))
            identity = [row[k] for k in ("bits", "width", "height", "rgb_sha256")]
            require(digest(identity[-1]) and min(identity[:3]) > 0 and
                    hashes.setdefault(name, identity) == identity, f"RGB or geometry differs for {name}")
            avif = name in AVIF
            kind = "AVIF" if avif else "HEIC"
            label = LABELS.get(name, name)
            panel = "holdout" if name in HOLDOUT else ("official" if avif else "original")
            trials = row["trials_ns_kib"]
            require(set(trials) == ({"upstream", "rust"} if avif else {"upstream", "rust", "same_codec"}),
                    "unexpected workers")
            values = {}
            for worker, pairs in trials.items():
                require(len(pairs) == 12 and all(t > 0 and m > 0 for t, m in pairs), "bad trial")
                values[worker] = (median(t for t, _ in pairs), max(m for _, m in pairs))
                for i, (t, m) in enumerate(pairs, 1):
                    samples.append((arch, kind, label, threads, worker, i, t, m))
            t0, m0 = values["upstream"]
            for worker in (["rust"] if avif else ["rust", "same_codec"]):
                t, m = values[worker]
                timing, memory = t * 2 <= t0, m * 10 <= m0 * 7
                key = kind if worker == "rust" else "HEIC-control"
                panels[key].append([arch, panel, key, label, threads, *identity, t0, m0, t, m, t0/t,
                                    100*(1-m/m0), int(timing), int(memory), int(timing and memory)])
    output.mkdir(parents=True, exist_ok=True)

    def save(name, fields, rows):
        with (output / f"{prefix}{name}.csv").open("w", newline="") as stream:
            writer = csv.writer(stream, lineterminator="\n")
            writer.writerow(fields)
            writer.writerows(rows)

    save("trials", "arch codec sample cpus worker trial ns kib".split(), samples)
    scores = []
    for key, rows in panels.items():
        for r in rows:
            scores.append([*r[:13], f"{r[13]:.5f}", f"{r[14]:.4f}", *r[15:]])
        for arch in sorted(SDK_SHA256):
            for count in (1, 2):
                subset = [r for r in rows if r[0] == arch and r[4] == count]
                speed = geometric_mean(r[13] for r in subset)
                memory = 100*(1-geometric_mean(1-r[14]/100 for r in subset))
                summary.append([arch, key, count, len(subset), f"{speed:.3f}", f"{memory:.2f}",
                                *(sum(r[i] for r in subset) for i in range(15, 18))])
    save("decode", FIELDS, scores)
    save("decode-summary", "arch codec cpus n speedup saved_percent time_ok memory_ok both_ok".split(), summary)
    return sha256((output / f"{prefix}trials.csv").read_bytes()).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("files", type=Path, nargs=2)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    print(reduce_reports([json.loads(f.read_text()) for f in args.files], args.output))
