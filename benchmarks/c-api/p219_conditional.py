#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Prepare the colour and layer tests which take external corpus and color inputs."""

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from p201_color import ROOT, reference
from p20_layers import OTHER
from p235.rounding import REFERENCE_CASES, verify as verify_rounding
from p24.precision import verify as verify_precision
from p25.precision import verify as verify_matrix

sys.path.insert(0, str(ROOT / "benchmarks"))
from pinned_input import fetch


def prepare(work, source, build, download):
    work.mkdir(parents=True, exist_ok=True)
    corpus = work / "layers"
    corpus.mkdir(exist_ok=True)
    manifest = json.loads((ROOT / "benchmarks/avif-gain/official.json").read_text())["libavif"]
    cache = Path(os.getenv("HEIF_P20_LAYER_INPUT", ROOT / "target/avif-iso/official/libavif/tests/data"))
    for name in OTHER:
        dest = corpus / f"{name}.avif"
        relative = f"tests/data/{dest.name}"
        if (cache / dest.name).is_file():
            shutil.copyfile(cache / dest.name, dest)
        elif download:
            fetch(
                f"https://raw.githubusercontent.com/AOMediaCodec/libavif/{manifest['rev']}/{relative}",
                dest,
                33554432,
            )
        if hashlib.sha256(dest.read_bytes()).hexdigest() != manifest["samples"][relative]:
            raise ValueError(f"unverified libavif input {relative}")
    (work / "grid").mkdir(exist_ok=True)
    exe, env = reference(source, build, work, False)
    env.update(P201_W="13", P201_H="9", P201_PATTERN="1")
    for case in ("P20 color edges", *REFERENCE_CASES):
        subprocess.run(
            [exe, case, "--rng-seed", "135", "-r", "compact"], cwd=work, env=env, check=True
        )


def verify(work):
    verify_rounding(work, native=False, sharp=False)
    verify_precision(work, native=False, sharp=False)
    verify_matrix(work, native=False, sharp=False)
    with (ROOT / "docs/p20/edges.csv").open() as f:
        expected = [
            row
            for row in csv.DictReader(f)
            if (row["width"], row["height"], row["pattern"]) == ("13", "9", "edge")
        ]
    with (work / "counts.csv").open() as f:
        actual = list(csv.DictReader(f))
    if len(expected) != 21 or len(actual) != len(expected):
        raise ValueError("missing edge policies")
    with (work / "edges.bin").open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    for row, old in zip(actual, expected, strict=True):
        if old["reference"] != digest or row != {
            k: v for k, v in old.items() if k not in ("width", "height", "pattern", "reference")
        }:
            raise ValueError(f"color drift {row} {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--download", action="store_true")
    parser.add_argument("--source", type=Path)
    parser.add_argument("--build", type=Path)
    args = parser.parse_args()
    if args.verify:
        verify(args.work)
    else:
        prepare(args.work.resolve(), args.source.resolve(), args.build.resolve(), args.download)
