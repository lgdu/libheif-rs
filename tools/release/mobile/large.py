#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Prepare the one pinned public image used by the optional mobile checks."""

import argparse
from hashlib import sha256
from pathlib import Path
import shutil
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("--data", type=Path)
    parser.add_argument("--file", type=Path)
    parser.add_argument("--source", type=Path, default=Path(__file__).resolve().parents[3])
    args = parser.parse_args()
    src = args.file
    if src is None:
        sys.path.insert(0, str(args.source / "benchmarks/heic-public"))
        from corpus import WORK, manifest, prepare

        entries = [
            r for r in manifest() if r["source"] == "heic.fyi" and r["path"] == "large-48mp-grid.heic"
        ]
        [(_, src)] = prepare(entries, args.data or WORK / "data", fetch=args.fetch)
    digest = "bf62ab0056e848f7a9fbec4254299d6be1da92a95569a781d3fa0e9e1875ab30"
    if src.stat().st_size != 6172972 or sha256(src.read_bytes()).hexdigest() != digest:
        raise ValueError("unexpected grid fixture")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    if src.resolve() != args.output.resolve():
        shutil.copyfile(src, args.output)


if __name__ == "__main__":
    main()
