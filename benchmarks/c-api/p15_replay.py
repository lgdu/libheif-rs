#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run both providers with the same 85 prebuilt Catch2 executables and replay the plugin subset."""
import argparse
import csv
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from p142_cases import case_rows, programs, replay
from p15_compare import ROOT, check, unique


def run(args):
    suites = list(programs(args.source / "tests", True))
    extra = list(dict.fromkeys(k[0] for k in unique(ROOT / "docs/p142-conditional.csv", 25)))
    if len(suites) != 85 or len(extra) != 10 or not set(extra).issubset(suites):
        raise ValueError("Unexpected test inventory")
    if args.original.samefile(args.rust):
        raise ValueError("Two distinct libheif.so.1 providers required")
    if not args.modules.is_dir() or not any(args.modules.iterdir()):
        raise ValueError("Supply the installed libheif plugin directory")
    args.work.mkdir(parents=True, exist_ok=False)
    empty = args.work / "empty"
    empty.mkdir()
    executables = {}
    for name in suites:
        parent = args.programs
        if args.unc_programs and name.startswith("uncompressed_") and name != "uncompressed_encode_multicomponent":
            parent = args.unc_programs
        exe = parent / name
        if not exe.is_file() or not os.access(exe, os.X_OK):
            raise ValueError(f"Missing test program {exe}")
        executables[name] = exe

    def test(name):
        (folder / name).symlink_to(executables[name])
        left = replay(folder, name, args.original, "original")
        right = replay(folder, name, args.rust, "candidate")
        return list(case_rows(folder, name, left, right))

    # Use separate working directories for each provider and run the two
    # module configurations sequentially. Every worker sees the same path.
    for label, names, modules in [("base", suites, empty), ("plugins", extra, args.modules)]:
        folder = args.work / label
        folder.mkdir()
        os.environ["LIBHEIF_PLUGIN_PATH"] = str(modules)
        with ThreadPoolExecutor(max_workers=args.jobs) as pool, (folder / "p142-cases.csv").open("w") as out:
            writer = csv.writer(out, lineterminator="\n")
            writer.writerow("suite case source original original_lines rust rust_lines".split())
            for rows in pool.map(test, names):
                writer.writerows(rows)
    check(args.work / "base", args.work / "plugins", args.work)
    if args.check:
        for name in ("cases.csv", "sections.csv"):
            if (args.work / name).read_bytes() != (ROOT / "docs/p15" / name).read_bytes():
                raise ValueError(f"Review changed results in {args.work / name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("source", "work", "original", "rust", "programs", "modules", "unc-programs"):
        parser.add_argument("--" + field, type=lambda path: Path(path).absolute(), required=field != "unc-programs")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--check", action="store_true", help="compare results with the P15 snapshot")
    run(parser.parse_args())
