#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recheck two all-feature Cargo runs, including the individually replayed tests."""

from argparse import ArgumentParser
import csv
from pathlib import Path
from shutil import copyfile

from conditional import cases, FIELDS, replayed

HOSTS = {"x86_64": "avx2", "aarch64": "neon"}


def inventory(work, simd):
    # Read both sources. A stale conditional.csv cannot stand in for a missing run.
    groups = replayed(work, simd)
    with (work / "conditional.csv").open(encoding="utf-8", newline="") as source:
        rows = csv.reader(source)
        if next(rows, None) != FIELDS or list(map(tuple, rows)) != groups:
            raise ValueError(f"{simd}: conditional summary differs from Cargo logs")
    regular = cases(work, "workspace", "ok")
    tests = {key: "regular" for key in regular}
    tests.update({(crate, harness, case): group for group, crate, harness, case, _ in groups})
    if len(tests) != len(regular) + len(groups):
        raise ValueError(f"{simd}: a test was counted twice")
    print(f"{simd}: {len(regular)} regular, {len(groups)} conditional, {len(tests)} total")
    return tests


def compare(paths, output):
    by_arch = {host: inventory(paths[host], simd) for host, simd in HOSTS.items()}
    keys = set().union(*by_arch.values())
    output.mkdir(exist_ok=True, parents=True)
    for host in HOSTS:
        copyfile(paths[host] / "conditional.csv", output / f"conditional-{host}.csv")
    with (output / "rust-tests.csv").open("w", encoding="utf-8", newline="") as stream:
        rows = csv.writer(stream, lineterminator="\n")
        rows.writerow(["crate", "harness", "test", *HOSTS])
        for key in sorted(keys):
            rows.writerow([*key, *(by_arch[arch].get(key, "") for arch in HOSTS)])


if __name__ == "__main__":
    cli = ArgumentParser(description=__doc__)
    for host in HOSTS:
        cli.add_argument("--" + host, type=Path, required=True, help="extracted run.* directory")
    cli.add_argument("--output", type=Path, required=True)
    args = cli.parse_args()
    compare({arch: getattr(args, arch) for arch in HOSTS}, args.output)
