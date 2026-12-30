#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the P22 playback, C ownership, budgets and reverse HDR panels."""

import argparse
from pathlib import Path

from p219_report import ARCHES, DOCS, digest, read, require, unique, write

PANELS = {
    "packets": (36, "file variant track"),
    "presentation": (24, "file variant"),
    "sequence-c": (12, "file variant"),
    "p222-prefix": (26, "codec call ignore_or_error"),
    "p222-reader": (60, "library codec input operation"),
    "p222-references": (68, "codec writer grouping action reader"),
    "p222-images": (20, "codec reader cap"),
    "p222-thresholds": (4, "codec reader"),
    "p222-sessions": (16, "registered_first reader api interrupted"),
    "p222-frames": (6, "reader api"),
    "p223-alpha": (24, "codec transfer alpha_bits stops"),
}
HOST = {"p222-prefix", "p222-reader"}


def snapshot(arch, name):
    filename = "presentation-aarch64" if name == "presentation" and arch == "aarch64" else name
    rows = read(DOCS / f"p22/{filename}.csv")
    if name in HOST:
        rows = [dict(row, arch=arch) for row in rows]
    return rows


def canonical(arch, name, rows):
    count, keys = PANELS[name]
    unique(rows, count, keys)

    def key(row):
        return tuple(row[field] for field in keys.split())

    reference = snapshot(arch, name)
    unique(reference, count, keys)
    expected = {key(r): r for r in reference}
    result = {}
    for row in rows:
        k = key(row)
        require(k in expected, f"{arch}/{name}: unknown {k}")
        different = [f for f in row.keys() | expected[k].keys() if row.get(f) != expected[k].get(f)]
        require(not different, f"{arch}/{name}: changed {different} for {k}")
        normalized = row.copy()
        if name in HOST:
            require(row["os"] == "Linux" and normalized.pop("arch") == arch, "incorrect native host")
        if name == "presentation":
            # AAC and Opus decoded by the two native FFmpeg builds can round
            # differently. Pin each host's PCM and require exact remux playback.
            require(
                row["pcm_sha256"] == expected[row["file"], "input"]["pcm_sha256"],
                "PCM changed after remux",
            )
            normalized.pop("pcm_sha256")
        result[k] = normalized
    return result


def reconcile(root, output):
    output.mkdir(parents=True, exist_ok=True)
    report = []
    for name, (count, _) in PANELS.items():
        files = [root / f"reports-{arch}/p22/{name}.csv" for arch in ARCHES]
        a, b = [canonical(arch, name, read(file)) for arch, file in zip(ARCHES, files, strict=True)]
        require(a == b, f"cross-platform difference in {name}")
        report.append(
            dict(
                panel=name,
                rows_per_host=count,
                **{f"{arch}_sha256": digest(path) for arch, path in zip(ARCHES, files, strict=True)},
            )
        )
    write(output, "p22-pair", report)
    print(len(report), "P22 panels compared,", sum(r["rows_per_host"] for r in report), "rows per host")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    reconcile(args.root, args.output)
