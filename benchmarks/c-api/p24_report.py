#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit P24 Linux reports including the second, opt-in C writer build."""

import argparse
from pathlib import Path

import p22_report as p22
import p23_report as p23
from p219_report import ARCHES, DOCS, digest, read, require, unique, write

# The strict C build is checked by the original P22 and P23 reports. Reuse
# their keys and restricted write-back deltas for the separate opted-in build.
REPLAY = ("p222-frames", "p222-images", "p222-references", "p222-sessions", "p222-thresholds",
          "p235-brands", "p235-directory", "p235-edits")
NATIVE = {"p24-direct-linux", "p24-sessions-linux"}
PANELS = {
    **{n: (p22 if n.startswith("p22") else p23).PANELS[n] for n in REPLAY},
    "p24-catalogue": (1106, "code subcode"),
    "p24-cli": (113, "tool case"),
    "p24-collection": (8, "source primary index"),
    "p24-deflate": (192, "codec case input action"),
    "p24-direct-linux": (465, "symbol"),
    "p24-grid": (240, "writer mode width height bits alpha sub420 brand"),
    "p24-joint": (48, "config point frame threads"),
    "p24-joint-preview": (24, "config point strict cap"),
    "p24-lossless": (288, "encoder mask format alpha switches"),
    "p24-messages": (64, "codec mask rgb autocorrect"),
    "p24-node": (16, "engine build sample id"),
    "p24-movie-alpha": (84, "codec case frame plane"),
    "p24-open": (32, "ctts cra clock split"),
    "p24-packed": (78, "layout storage version"),
    "p24-public-write": (357, "codec source path"),
    "p24-regions": (228, "codec writer mask_kind mask_bits mode"),
    "p24-sensor": (192, "compression x y order turn mirror"),
    "p24-separate": (18, "depth crop nal_length"),
    "p24-sessions-linux": (118, "index"),
    "p24-slices": (60, "codec axes alpha slice"),
    "p24-storage": (136, "writer encoder chroma bits enabled reader"),
    "p24-write": (192, "codec case input action"),
}


def stem(name, arch):
    return f"{name}-{arch}" if name in NATIVE else name


def canonical(arch, name, rows):
    if name in REPLAY:
        if name in p22.PANELS:
            return p22.canonical(arch, name, rows, p24=True)
        table = p23.canonical(name, rows)
        pin = next(p for p in read(p23.PINNED) if p["panel"] == name)
        require(p23.fingerprint(table) == p23.revised_pin(name, pin)["normalized_sha256"],
                f"{arch}/{name}: unexpected change to imported writer")
        return table
    count, fields = PANELS[name]
    unique(rows, count, fields)
    result = {}
    for entry in rows:
        row = entry.copy()
        key = tuple(row[k] for k in fields.split())
        if name in NATIVE:
            require(row.pop("target") == f"linux-{arch}", "incorrect native C client")
        result[key] = row
    return result


def match(name, first, second, sources):
    if first != second:
        key = next(k for k in sorted(first.keys() | second.keys()) if first.get(k) != second.get(k))
        a, b = first.get(key, {}), second.get(key, {})
        changed = sorted(f for f in a.keys() | b.keys() if a.get(f) != b.get(f))
        raise ValueError(f"{name}: {sources} differ at {key} for {changed}")


def reconcile(root, output, published=DOCS / "p24"):
    summary = []
    for arch in ARCHES:
        directory = root / f"reports-{arch}/p24"
        panels = {p.stem for p in directory.glob("*.csv")}
        expected = {stem(name, arch) for name in PANELS}
        require(panels == expected, f"{arch}: unexpected P24 panels {panels ^ expected}")
    for name, (count, _) in PANELS.items():
        tables = {}
        hashes = {}
        for arch in ARCHES:
            file = root / f"reports-{arch}/p24/{stem(name, arch)}.csv"
            tables[arch] = canonical(arch, name, read(file))
            hashes[f"{arch}_sha256"] = digest(file)
            # The approved P22/P23 changes are checked against their historical
            # observations in canonical(). Never use the current run as its own pin.
            if name not in REPLAY:
                ref = published / f"{stem(name, arch)}.csv"
                match(name, tables[arch], canonical(arch, name, read(ref)), f"{arch} and reference")
        match(name, *(tables[a] for a in ARCHES), "native platforms")
        summary.append(dict(panel=name, rows_per_host=count, **hashes))
    output.mkdir(parents=True, exist_ok=True)
    write(output, "p24-pair", summary)
    print(len(summary), "P24 panels compared,", sum(r["rows_per_host"] for r in summary),
          "observations per host")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    reconcile(args.root, args.output)
