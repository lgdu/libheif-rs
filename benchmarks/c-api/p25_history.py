#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reproduce the *failed* initial P25 Linux comparison from its six original ZIPs.

Keep this diagnostic separate from the acceptance gate. No substitution of an
earlier trial, no retry within a trial, no normalization of missing pictures.
"""
from argparse import ArgumentParser
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

import p23_report as p23
import p25_report as p25
from p219_report import ARCHES, DOCS, digest, read, require, unique, write
from p225_archives import locate, members
from p24.linux_rebuilds import inspect
from p24_support import cold_seeks


def compare_seek(previous, current):
    """Keep every changed field, including empty timestamps and checksums."""
    before, after = (p23.canonical("p232-entry", rows) for rows in (previous, current))
    require(before.keys() == after.keys(), "different player cases")
    for file, target in sorted(before):
        a, b = before[file, target], after[file, target]
        require(a.keys() == b.keys(), "different player columns")
        for field in a:
            if a[field] != b[field]:
                yield dict(file=file, target_ms=target, field=field, reference=a[field], first=b[field])


def check_player_control(roots, pins, experiment):
    """Bind both diagnostics-only revisions to their own ZIPs by name and hash."""
    sources = {
        "caps": {"tail": "gst-tail-control", "negotiation": "gst-negotiation-control",
                 "caps-control": "gst-caps"},
        "trace": {"tail": "gst-tail-trace", "negotiation": "gst-negotiation-trace",
                  "caps-control": "gst-caps-trace", "trace80": "gst-entry-80"},
    }[experiment]
    extra = read(pins / f"{experiment}-run.csv")
    unique(extra, 2, "arch")
    require({r["arch"] for r in extra} == set(ARCHES) and len({r["run_id"] for r in extra}) == 1,
            "missing player control")
    for r in extra:
        arch = r["arch"]
        require(r["artifact"] == "player-" + arch and r["conclusion"] == "success",
                "wrong player control")
        files = members(locate(roots, r))
        require(len(files) == len(sources), "wrong player inventory")
        for table, prefix in sources.items():
            require(files[table + ".csv"] == r[table.replace("-", "_") + "_sha256"] ==
                    digest(pins / f"{prefix}-{arch}.csv"), (arch, table))
    print(f"{experiment}: both original ZIPs and {2 * len(sources)} player reports verified.")


def reproduce(roots, output, pins=DOCS / "p25"):
    entries = read(pins / "linux-first.csv")
    unique(entries, 6, "artifact")
    require(len({r["run_id"] for r in entries}) == len({r["revision"] for r in entries}) == 1
            and all(r["conclusion"] == "failure" for r in entries), "not a single failed run")
    paths = {r["artifact"]: locate(roots, r) for r in entries}
    require(set(paths) == {f"{kind}-{a}" for a in ARCHES for kind in ("candidate", "reports", "provisional")},
            "wrong first-run artifacts")
    packages = read(pins / "linux-rebuilds.csv")
    native = {r["panel"]: r for r in read(pins / "p25-pair.csv")}
    expected = {r["panel"]: r for r in read(p23.PINNED)}
    checks, differences = [], []
    with TemporaryDirectory() as temp:
        root = Path(temp)
        folders = {arch: root / arch for arch in ARCHES}
        for arch, folder in folders.items():
            folder.mkdir()
            _, build = inspect(paths["candidate-" + arch].parent, arch, entries[0]["revision"])
            repeats = [r for r in packages if r["arch"] == arch]
            require(len(repeats) == 2 and all(str(build[k]) == r[k] for r in repeats for k in (
                "revision", "package_bytes", "package_sha256", "files", "shared_sha256", "static_sha256"
            )), f"{arch}: different installed libraries")
            source = paths["reports-" + arch]
            hashes = members(source)
            other = members(paths["provisional-" + arch])
            for table in ("c-read.csv", "c-sequences-public.csv", "p23/p232-players.csv"):
                require(hashes[table] == digest(DOCS / table), (arch, table))
            for panels, entries_by_path, prefix in ((p25.MAIN, hashes, "p25/"), (p25.PROVISIONAL, other, "")):
                names = {name for name in entries_by_path if name.startswith(prefix + "p25-") and name.endswith(".csv")}
                require(names == {f"{prefix}p25-{name}.csv" for name in panels}, (arch, prefix))
                for name in panels:
                    require(entries_by_path[f"{prefix}p25-{name}.csv"] == native[name][arch + "_sha256"],
                            (arch, name))
            actual = {n for n in hashes if n.startswith("p23/") and n.endswith(".csv")}
            require(actual == {f"p23/{name}.csv" for name in p23.PANELS}, "changed P23 inventory")
            with ZipFile(source) as z:
                (folder / "p24-gst-entry.csv").write_bytes(z.read("p24-gst-entry.csv"))
                for name in p23.PANELS:
                    path = folder / (name + ".csv")
                    path.write_bytes(z.read("p23/" + path.name))
                    rows = read(path)
                    observed = p23.fingerprint(p23.canonical(name, rows))
                    pin = expected[name]
                    require(str(len(rows)) == pin["rows_per_host"], (arch, name))
                    matches = observed == pin["normalized_sha256"]
                    require(matches == ((arch, name) != ("x86_64", "p232-entry")), (arch, name, observed))
                    if name == "p232-entry":
                        evidence = DOCS / ("p23/p232-entry.csv" if matches else "p24/gst-preflight-x86_64.csv")
                        require(digest(path) == digest(evidence), f"{arch}: different player observation")
                        for change in compare_seek(read(DOCS / "p23/p232-entry.csv"), rows):
                            differences.append(dict(arch=arch, **change))
                    checks.append(dict(arch=arch, panel=name, rows=len(rows), sha256=digest(path),
                                       normalized_sha256=observed, matches=int(matches)))
        require(len(differences) == 5, "initial seek difference lost")
        cold_seeks(folders, root)
        output.mkdir(parents=True, exist_ok=True)
        write(output, "linux-first-p23", checks)
        write(output, "linux-first-differences", differences)
        (output / "gst-entry-first.csv").write_bytes((root / "gst-entry.csv").read_bytes())
    print("Reproduced first Linux failure: 1 P23 row, 5 fields. P25 native tables and packages unchanged.")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("roots", nargs="+", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--player-control", action="store_true", help="also check the P25 hvcC and 80 ms traces")
    args = parser.parse_args()
    reproduce(args.roots, args.output)
    if args.player_control:
        for trial in ("caps", "trace"):
            check_player_control(args.roots, DOCS / "p25", trial)
