#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P20.1. Stream visible samples for all 8/10/12-bit states from libheif into Rust."""
import argparse
import csv
import os
import platform
import subprocess
from hashlib import sha256
from pathlib import Path

from p181_color import ROOT, build_oracle, load_source


def reference(source, build, work, sharp):
    text, opts = load_source(source, build, sharp)
    # v1.23.7's fixture allocates floor-sized chroma planes because the
    # upstream test always uses 12x8. Only fix the fixture for odd extents.
    for old, new in [
        ("const std::vector<int> hdr = {12};", "const std::vector<int> hdr = {10, 12};"),
        ("const std::vector<int> both = {8, 12};", "const std::vector<int> both = {8, 10, 12};"),
        ("? width : width / 2;", "? width : (width + 1) / 2;"),
        (": height / 2;", ": (height + 1) / 2;"),
    ]:
        if text.count(old) != 1:
            raise ValueError(f"Unexpected conversion.cc: {old}")
        text = text.replace(old, new)
    text += "\n" + Path(__file__).with_suffix(".inc").read_text()
    text += "\n" + (Path(__file__).parent / "p235/rounding.inc").read_text()
    text += "\n" + (Path(__file__).parent / "p24/precision.inc").read_text()
    return build_oracle(source, build, work, sharp, text, opts)


def main():
    parser = argparse.ArgumentParser()
    for arg in ("source", "build", "work"):
        parser.add_argument("--" + arg, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--sharp", action="store_true")
    parser.add_argument("--native", action="store_true", help="measure compiler-default rounding separately")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    work = args.work
    work.mkdir(parents=True, exist_ok=True)
    flags = (args.build / "libheif/CMakeFiles/heif.dir/flags.make").read_text()
    if ("-ffp-contract=off" in flags) == args.native:
        raise ValueError("Use --native only with the compiler-default FP settings")
    exe, env = reference(args.source, args.build, work, args.sharp)
    rust = dict(os.environ, P201_DIR=str(work))
    disabled = set(filter(None, rust.get("HEIF_RS_DISABLED", "").split(",")))
    if not args.sharp:
        disabled.add("sharpyuv")
    if args.sharp and "sharpyuv" in disabled:
        raise ValueError("SharpYUV disabled")
    rust["HEIF_RS_DISABLED"] = ",".join(sorted(disabled))
    from p235.rounding import compare
    compare(ROOT, exe, env, rust, work, args.native, args.sharp)
    (work / "differences.log").write_text("")
    rows = []
    for width, height in [(12, 8), (13, 8), (12, 9), (13, 9), (1, 9), (13, 1), (1, 1)]:
        for p, pattern in enumerate(["ramp", "edge"]):
            env.update(P201_W=str(width), P201_H=str(height), P201_PATTERN=str(p))
            subprocess.run([exe, "P20 color edges", "--rng-seed", "135", "-r", "compact"],
                           cwd=work, env=env, check=True)
            subprocess.run(["cargo", "test", "--locked", "-p", "heif-pixels", "--test", "color_state",
                            "--", "--ignored", "--exact", "edges::compare_reference"],
                           cwd=ROOT, env=rust, check=True)
            with (work / "counts.csv").open() as file:
                counts = list(csv.DictReader(file))
            if len(counts) != 21 or sum(int(r["pairs"]) for r in counts) != 112**2 * 7:
                raise ValueError("Incomplete edge coverage")
            digest = sha256((work / "edges.bin").read_bytes()).hexdigest()
            rows.extend(dict(width=width, height=height, pattern=pattern, **r, reference=digest)
                        for r in counts)
    suffix = "-sharp" if args.sharp else ""
    if args.native:
        suffix += f"-native-{platform.machine()}"
    output = work / f"edges{suffix}.csv"
    with output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    print(output)
    if args.check and output.read_bytes() != (ROOT / "docs/p20" / output.name).read_bytes():
        raise ValueError("Edge reference changed")
    for r in rows:
        if int(r["alpha_delta"]) or (not args.native and int(r["different"])):
            raise ValueError(f"Different visible samples: {r}")


if __name__ == "__main__":
    main()
