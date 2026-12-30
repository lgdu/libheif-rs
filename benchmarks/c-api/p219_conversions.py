#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify all eight P19/P20 colour jobs, including compiler-default rounding."""

import argparse
from itertools import product
from pathlib import Path

from p219_report import DOCS, digest, read, require, write


def conversions(root):
    for arm, sharp, native in product((False, True), repeat=3):
        arch = "aarch64" if arm else "x86_64"
        flag = "ON" if sharp else "OFF"
        rounding = "native" if native else "separate"
        folder = root / f"color-ubuntu-24.04{'-arm' if arm else ''}-{flag}-{rounding}"
        suffix = "-sharp" if sharp else ""
        edges = "edges" + suffix
        patterns = "patterns" + ("-native-arm" if native and arm else "") + suffix
        actual = edges + (f"-native-{arch}" if native else "")
        expected = actual if arm else edges
        for name, old, n in [
            ("color" + suffix, "p19/color" + suffix, 7),
            (patterns, "p19/" + patterns, 28),
            ("p20/" + actual, "p20/" + expected, 294),
        ]:
            source = folder / f"{name}.csv"
            proof = f"{old}.csv"
            rows = read(source)
            require(len(rows) == n, f"wrong coverage for {source}")
            sha = digest(source)
            require(sha == digest(DOCS / proof), f"review conversion differences in {source}")
            yield dict(
                arch=arch,
                sharp=flag,
                rounding=rounding,
                report=f"{name}.csv",
                reference=proof,
                rows=n,
                sha256=sha,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Unpacked color-ubuntu-24.04-* artifacts")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(exist_ok=True, parents=True)
    write(args.output, "conversions", conversions(args.root))
