#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay macOS matrix-profile probes through Little CMS on another host."""

import argparse
import csv
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from p182_grid import require
from p214_icc import lcms
from p218_devices import codes, convert
from p218_profiles import inputs
from p223_colorsync import floating, probes


def profiles(cache, tmp, download):
    for name, kind, path in inputs(cache, download):
        if kind != "matrix":
            continue
        yield name, path
        if name == "D7":
            for major in (3, 2):
                # Same independent header controls as the macOS import test.
                raw = bytearray(path.read_bytes())
                raw[84:100] = bytes(16)
                raw[8] = major
                control = tmp / f"D7-v{major}-no-id.icc"
                control.write_bytes(raw)
                yield control.stem, control


def measure(worker, path, intent, mode, mac):
    groups = list(probes(mode))
    vectors = np.array([rgb for _, rgb in groups], dtype="<u2")
    samples = [x * 65535 for _, rgb in groups for x in floating(mode, rgb)]
    current = convert(worker, path, mode, intent, vectors, False)
    results, version = lcms(samples, path, intent, mode == "source")
    reference = np.array(results).reshape(-1, 3)
    delta = abs(codes(current) - codes(reference))
    white = [group for group, _ in groups].index("white")
    # Import failure is an observation with zero system pixels.
    if len(mac) == 1 and mac[0]["group"] == "system-rejected":
        require(mac[0]["samples"] == "0", "rejected profile has samples")
        state = "system-rejected"
    else:
        require(sum(int(row["samples"]) for row in mac) == len(groups), "system probe count")
        state = "compared"
        for row in mac:
            if row["samples"] != "1":
                continue
            [pos] = [i for i, (name, _) in enumerate(groups) if name == row["group"]]
            expected = [float(x) for x in row["rust_rgb"].split()]
            require(
                len(expected) == 3 and np.max(abs(current[pos] - expected)) <= 0.0000001,
                "macOS and Linux Rust probes differ",
            )

    def rgb(p):
        return " ".join(f"{x:.7f}" for x in p)

    return [
        state,
        len(groups),
        version,
        f"{delta.mean():.5f}",
        int(delta.max()),
        f"{np.max(abs(current - reference)):.7f}",
        rgb(reference[white]),
        rgb(current[white]),
    ]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for arg in ("worker", "cache", "macos", "output"):
        p.add_argument("--" + arg, type=Path, required=True)
    p.add_argument("--download", action="store_true")
    args = p.parse_args()
    with args.macos.open(newline="") as f:
        macos = list(csv.DictReader(f))
    rows = []
    with TemporaryDirectory() as folder:
        for label, path in profiles(args.cache, Path(folder), args.download):
            for intent, mode in product((1, 3), ("source", "display", "hdr-clip", "hdr-shoulder")):
                mac = [
                    r
                    for r in macos
                    if (r["target"], r["intent"], r["mode"]) == (label, str(intent), mode)
                ]
                rows.append([label, intent, mode, *measure(args.worker, path, intent, mode, mac)])
    require(len(rows) == 48, "incomplete matrix control panel")
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(
            "target intent mode system samples lcms mean_code16 max_code16 peak_float_delta lcms_white rust_white".split()
        )
        writer.writerows(rows)
    print(len(rows), "matrix controls,", sum(row[4] for row in rows), "samples")


if __name__ == "__main__":
    main()
