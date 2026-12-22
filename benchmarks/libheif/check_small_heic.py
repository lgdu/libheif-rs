#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Diagnose small-picture CTU differences separately from matched benchmarks."""
import json
from tempfile import TemporaryFile
from types import SimpleNamespace

import fidelity
import run


def check(args, size):
    case = args.case[0]
    with TemporaryFile() as rgb, TemporaryFile() as original, TemporaryFile() as rust:
        run.pattern(rgb, size)
        run.once(args, case, rgb, size, original)
        run.rust_once(args, case, rgb, size, "time", rust)
        original.seek(0)
        rust.seek(0)
        return {
            "width": size[0],
            "height": size[1],
            "files_identical": original.read() == rust.read(),
            "reference": fidelity.check(run.once, args, case, rgb, original, size),
            "rust": fidelity.check(run.once, args, case, rgb, rust, size),
        }


if __name__ == "__main__":
    args = SimpleNamespace(case=["heic-encode"], quality=80, threads=1, warnings=set())
    versions = dict(line.split("\t", 1) for line in run.invoke(["info"], args.warnings).splitlines())
    run.check_rust_workers(args, versions)
    print(json.dumps({
        "scope": "heic-small-ctu-diagnostic",
        "versions": versions,
        "quality": args.quality,
        "threads": args.threads,
        "samples": [check(args, size) for size in [(1, 1), (32, 32), (49, 98), (63, 64)]],
    }, indent=2))
