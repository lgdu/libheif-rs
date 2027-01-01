#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check the native CI summaries against a fresh local replay.

The primary and repeat runs intentionally use some of the same artifact names.
Pass the primary run's extracted reports here. The repeat SDK binaries are
checked separately by p24/linux_rebuilds.py and p24/desktop/rebuilds.py.
"""
from argparse import ArgumentParser
from pathlib import Path
from shutil import copyfile

from p219_report import DOCS, digest, read, require, write


# (artifact, local output, count, entry to preserve in the new directory).
SUMMARIES = (
    ("linux-summary", "summary", 26, None),
    ("p219-summary", "p219-pair", 17, "regression.csv"),
    ("p22-summary", "p22-pair", 1, "p22-pair.csv"),
    ("p23-summary", "p23-pair", 1, "p23-pair.csv"),
    ("p24-summary", "p24-pair", 1, "p24-pair.csv"),
    ("p25-native", "p25-native", 5, "p25-native.csv"),
)
# Keep the primary counts and the current raw differences next to the
# new tables. Reuse other immutable observations only after a byte check.
PUBLISH = {
    "public", "platform-comparison", "platform-differences", "gst-entry", "desktop",
    "conversions", "precision", "p24-browser", "vvc-replay",
}


def compare(downloads, replay):
    rows, publish = [], []
    for artifact, local, count, keep in SUMMARIES:
        left, right = downloads / artifact, replay / local
        names = sorted(f.name for f in left.glob("*.csv"))
        require(len(names) == count and names == sorted(f.name for f in right.glob("*.csv")),
                f"{artifact}: summary inventory")
        for name in names:
            source, result = left / name, right / name
            require(source.read_bytes() == result.read_bytes(), f"{artifact}/{name}: replay differs")
            rows.append(dict(artifact=artifact, table=name, rows=len(read(source)), sha256=digest(source)))
            if keep == name:
                publish.append(source)
        require(not keep or keep in names, f"{artifact}: missing {keep}")
    return rows, publish


def supplement(directory, control):
    files = sorted(directory.glob("*.csv"))
    require(len(files) == 35 and PUBLISH <= {p.stem for p in files}, "supplemental inventory")
    rows, publish = [], []
    for source in files:
        prior = control / source.name
        same = source.read_bytes() == prior.read_bytes()
        current = not same or source.stem in PUBLISH
        path = ("p25/" if current else "p24/") + source.name
        rows.append(dict(table=source.name, rows=len(read(source)), sha256=digest(source),
                         p24_sha256=digest(prior), same_as_p24=int(same), path=path))
        if current:
            publish.append(source)
    return rows, publish


def archive(downloads, replay, support, output):
    summaries, saved = compare(downloads, replay)
    extra, fresh = supplement(support, DOCS / "p24")
    output.mkdir(parents=True, exist_ok=True)
    for item in saved + fresh:
        copyfile(item, output / item.name)
    write(output, "summaries", summaries)
    write(output, "supplemental", extra)
    print(f"{len(summaries)} matching CI tables, {len(extra)} supplemental tables, "
          f"{len(fresh)} supplemental tables copied")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, help="one extracted folder per workflow artifact")
    parser.add_argument("--replay", type=Path, required=True, help="parent of local p13-linux comparison outputs")
    parser.add_argument("--support", type=Path, required=True, help="p24_support and p219_conversions output")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    archive(args.reports, args.replay, args.support, args.output)
