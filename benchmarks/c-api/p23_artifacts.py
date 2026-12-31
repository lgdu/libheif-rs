#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read extracted CI artifacts and local P23.3 output without copying any images."""

import argparse
import csv
from itertools import product
from pathlib import Path
from shutil import copyfile

from p219_report import ARCHES, DOCS, digest, read, require, unique, write
from p23_report import PANELS, reconcile

HOSTS = {
    "linux-x86_64": "reports-x86_64",
    "linux-aarch64": "reports-aarch64",
    "macos-arm64": "sdk-macos-arm64",
    "windows-x86_64-gnu": "sdk-windows-x86_64-gnu",
}
CLIENTS = (
    "c-enums",
    "history",
    "owners",
    "private",
    "reload-rust-0",
    "reload-rust-1",
    "reload-upstream-1",
)
CODECS = {
    "coverage": (19, "file tile"),
    "fields": (34, "file storage"),
    "ink": (32, "file intent"),
    "layers": (252, "case discard layers_read"),
    "levels": (84, "case discard"),
    "palette": (30, "file"),
}


def one(root, filename):
    found = list(root.rglob(filename))
    require(len(found) == 1, f"{root}: expected one {filename}, got {len(found)}")
    return found[0]


def total(rows, key):
    return sum(int(x[key]) for x in rows)


def raw_differences(panel, left, right):
    """Show both original values for every differing field, in primary key order."""
    fields = PANELS[panel][1].split()

    def by_key(rows):
        indexed = {tuple(row[k] for k in fields): row for row in rows}
        require(len(indexed) == len(rows), f"duplicate key in {panel}")
        return indexed

    a, b = by_key(left), by_key(right)
    require(a.keys() == b.keys(), f"unmatched {panel} rows")
    for key in sorted(a):
        require(a[key].keys() == b[key].keys(), f"unmatched {panel} columns")
        for field, value in a[key].items():
            if value != b[key][field]:
                identity = " ".join(f"{k}={v}" for k, v in zip(fields, key, strict=True))
                yield panel, identity, field, value, b[key][field]


def linux(root, output):
    reconcile(root, output)
    changes = []
    for key in PANELS:
        name = key + ".csv"
        x, arm = [root / folder / "p23" / name for folder in ("reports-x86_64", "reports-aarch64")]
        copyfile(x, output / name)
        if digest(x) != digest(arm):
            copyfile(arm, output / (key + "-aarch64.csv"))
            changes.extend(raw_differences(key, read(x), read(arm)))
    with (output / "platform-differences.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["panel", "row_key", "field", "x86_64", "aarch64"])
        writer.writerows(changes)
    require(
        digest(root / "p23-summary/p23-pair.csv") == digest(output / "p23-pair.csv"),
        "CI summary differs from the original P23 reports",
    )
    for key, origin in {
        "p22-pair": "p22-summary",
        "regression": "p219-summary",
        "public": "p219-summary",
        "direct": "p219-summary",
        "p13-native": "linux-summary",
    }.items():
        name = key + ".csv"
        copyfile(root / origin / name, output / name)


def desktop(root, output):
    report = []
    for key in CLIENTS:
        name = "p235-" + key
        baseline = None
        for host, artifact in HOSTS.items():
            source = one(root / artifact, name + ".csv")
            data = read(source)
            unique(data, *PANELS[name])
            if baseline is None:
                baseline = data
            require(data == baseline, f"{host}: review native differences in {key}")
            report.append(dict(host=host, panel=name, rows=len(data), sha256=digest(source)))
    write(output, "desktop", report)
    copyfile(one(root / HOSTS["macos-arm64"], "p233-white.csv"), output / "p233-white-macos.csv")


def conditional(root, local, output):
    report = []
    arm = root / "conditional-aarch64"
    for key, spec in CODECS.items():
        name = "p233-" + key
        x_file = local / (name + ".csv")
        arm_file = one(arm, name + ".csv")
        x86, native = read(x_file), read(arm_file)
        for table in (x86, native):
            unique(table, *spec)
        for a, b in zip(x86, native, strict=True):
            if key == "ink":
                # Different LCMS versions can move the reference, never the
                # Rust output, the selected profile or the permitted error.
                for row in (a, b):
                    require(row.pop("pillow_lcms"), "missing CMM version")
                    count, mean = row.pop("different"), row.pop("mean_delta")
                    if row["policy"] == "ok":
                        require(
                            0 <= int(count) <= int(row["rgb_samples"]) * 3
                            and 0 <= float(mean) <= 1
                            and int(row["max_delta"]) <= 1,
                            "CMYK transform error",
                        )
                    else:
                        require(count == mean == "", "no pixels expected for an unsupported profile")
            require(a == b, f"P23.3 host difference in {name} ({list(a.items())[0]})")
        report.append(
            dict(
                panel=name,
                rows_per_host=len(x86),
                x86_64_sha256=digest(x_file),
                aarch64_sha256=digest(arm_file),
            )
        )
        copyfile(x_file, output / x_file.name)
        if key == "ink":
            copyfile(arm_file, output / "p233-ink-aarch64.csv")
    write(output, "p233-pair", report)
    copyfile(one(arm, "conditional.csv"), output / "conditional-aarch64.csv")
    copyfile(local / "conditional-x86_64.csv", output / "conditional-x86_64.csv")


def vvc(root, output):
    report = []
    reference = {}
    for arch, compiler in product(ARCHES, ("gcc", "clang")):
        key = f"{arch}-{compiler}"
        path = one(root / ("p234-" + key), "vvc-" + key + ".csv")
        rows = read(path)
        unique(rows, 648, "version flags dispatch encoder quality plane")
        require(all(r["arch"] == arch for r in rows), f"host mismatch: {key}")
        for r in rows:
            seq = (r["encoder"], r["quality"], r["plane"])
            pair = (r["packet_sha256"], r["ffmpeg_sha256"])
            require(reference.setdefault(seq, pair) == pair, "changed VVC source or FFmpeg reference")
            require((int(r["different"]) == 0) == (r["direct_sha256"] == r["ffmpeg_sha256"]), key)
        for version, flags, dispatch in sorted(
            {(r["version"], r["flags"], r["dispatch"]) for r in rows}
        ):
            group = [
                r
                for r in rows
                if (r["version"], r["flags"], r["dispatch"]) == (version, flags, dispatch)
            ]
            changed = [r for r in group if int(r["different"])]
            settings = len({(r["encoder"], r["quality"]) for r in changed})
            packets = len({r["packet_sha256"] for r in changed})
            require(len(group) == 27 and len({r["packet_sha256"] for r in group}) == 8, key)
            affected = key == "aarch64-gcc" and flags == "-O2 -DNDEBUG" and dispatch != "scalar"
            require(
                (settings, packets, len(changed)) == ((6, 5, 16) if affected else (0, 0, 0)),
                f"review {key} {version} {flags} {dispatch}",
            )
            report.append(
                dict(
                    host=key,
                    version=version,
                    flags=flags,
                    dispatch=dispatch,
                    different_settings=settings,
                    different_packets=packets,
                    different_planes=len(changed),
                    samples=total(group, "different"),
                    max_delta=max(int(r["max_delta"]) for r in group),
                )
            )
        copyfile(path, output / path.name)
    write(output, "vvc", report)


def rounding(root, output):
    summary = []
    for arch, sharp, native in product(ARCHES, ("ON", "OFF"), ("separate", "native")):
        runner = "ubuntu-24.04" + ("-arm" if arch == "aarch64" else "")
        path = one(root / f"color-{runner}-{sharp}-{native}", "p235-rounding.csv")
        rows = read(path)
        unique(rows, 84, "width height pattern bits route")
        require(
            all(
                int(row["native"]) == (native == "native") and int(row["sharp"]) == (sharp == "ON")
                for row in rows
            ),
            "wrong rounding build",
        )
        if sharp == "OFF" and native == "separate" and arch == "x86_64":
            copyfile(path, output / path.name)
        for route in sorted({r["route"] for r in rows}):
            subset = [r for r in rows if r["route"] == route]
            summary.append(
                dict(
                    arch=arch,
                    sharp=sharp,
                    rounding=native,
                    route=route,
                    cases=len(subset),
                    checked=total(subset, "checked"),
                    unwritten=total(subset, "unwritten"),
                    differences=total(subset, "different"),
                    max_delta=max(int(r["max_abs"]) for r in subset),
                    model_differences=total(subset, "model_different"),
                    tail=total(subset, "tail"),
                    tail_differences=total(subset, "tail_different"),
                    sha256=digest(path),
                )
            )
    write(output, "p235-rounding-summary", summary)


def lifetime(record):
    """Require full collection only for browsers where the probe can force it."""
    row = record.copy()
    require(row["forced_gc"] in ("1", "0"), "GC control flag")
    controlled = row["forced_gc"] == "1"
    require(controlled == (row["profile"] == "chromium"), "unexpected collection policy")
    require(row["listeners"] == "0", "stale cancellation listeners")
    for created, freed in (("memories", "freed_memories"), ("output_views", "freed_views")):
        count, reclaimed = int(row[created]), int(row.pop(freed))
        require(0 <= reclaimed <= count and count > 0, "invalid collection count")
        require(not controlled or reclaimed == count, "retained browser output")
    return row


def browsers(local, hosted, output):
    """Compare two fresh builds on the same browser versions."""
    for name in ("p232-web", "p232-surfaces"):
        filename = name + ".csv"
        require(read(local / filename) == read(hosted / filename), f"browser outputs changed in {name}")
        copyfile(local / filename, output / filename)
    for name in ("p223-canvas", "web-routing"):
        filename = name + ".csv"
        require(
            read(hosted / filename) == read(DOCS / "p22" / filename), f"P22 control changed in {name}"
        )
        copyfile(hosted / filename, output / filename)
    initial = local / "p232-lifetime.csv"
    replay = hosted / initial.name
    a, b = read(initial), read(replay)
    for rows in (a, b):
        unique(rows, 12, "profile stage victim")
    require([lifetime(r) for r in a] == [lifetime(r) for r in b], "changed worker behavior")
    copyfile(initial, output / initial.name)
    copyfile(replay, output / "p232-lifetime-hosted.csv")


def controls(root, control, output, *, p24=False):
    """Use the secondary desktop builds as checks, never as additional platforms."""
    report = []
    for host, artifact in HOSTS.items():
        if host.startswith("linux-"):
            continue
        sources = {path.name: path for path in (root / artifact / "apps").glob("*.csv")}
        copies = {path.name: path for path in (control / artifact / "apps").glob("*.csv")}
        expected = {"p222-prefix.csv", "p222-reader.csv", "plugins-0.csv", "plugins-1.csv"}
        expected.update(f"p235-{name}.csv" for name in CLIENTS)
        if host == "macos-arm64":
            expected.update(("p223-colorsync.csv", "p233-white.csv"))
        if p24:
            targets = ["macos-arm64"] if host == "macos-arm64" else ["windows-gnu", "windows-msvc"]
            expected.update(f"p24-{name}-{target}.csv" for name, target in
                            product(("direct", "sessions"), targets))
        require(sources.keys() == copies.keys() == expected, "desktop control inventory")
        for name in sorted(sources):
            before, after = sources[name], copies[name]
            require(digest(before) == digest(after), f"{host} control changed in {name}")
            # The two lifecycle counters have one row and no header.
            count = 1 if name.startswith("plugins-") else len(read(before))
            report.append(dict(host=host, panel=before.stem, rows=count, sha256=digest(before)))
    write(output, "desktop-control", report)


def packages(root, output):
    for name in ("offline.csv", "default-sdk.csv"):
        copyfile(root / "p193-summary" / name, output / name)
    links = []
    for arch in ARCHES:
        directory = root / f"sdk-linkage-{arch}"
        (link,) = read(directory / "sdk-linkage.csv")
        require(link["arch"] == arch, "wrong SDK consumer architecture")
        for name in ("c-read", "c-sequences", "c-sequences-public"):
            require(
                digest(directory / f"{name}.csv") == digest(DOCS / f"{name}.csv"),
                f"{arch} SDK changed {name}",
            )
        for name, key, target in (
            ("rust", "public", "sdk-rust"),
            ("c-heic-wide", "wide", "sdk-wide"),
            ("c-static-sequences", "static_sequences", "sdk-static"),
        ):
            source = directory / f"{name}.csv"
            signature = link[key + "_sha256"]
            require(digest(source) == signature, f"{arch} SDK transcript changed for {name}")
            if links:
                require(links[0][key + "_sha256"] == signature, f"SDKs disagree on {name}")
            else:
                copyfile(source, output / f"{target}.csv")
        require(link["frames_sha256"] == digest(DOCS / "c-sequences-public.csv"), "SDK frames changed")
        links.append(link)
    write(output, "sdk-linux", links)


def collect(root, local, control, hosted, output):
    output.mkdir(parents=True, exist_ok=True)
    linux(root, output)
    desktop(root, output)
    controls(root, control, output)
    browsers(local, hosted, output)
    packages(root, output)
    conditional(root, local, output)
    vvc(root, output)
    rounding(root, output)
    for stem in (
        "p233-orientation",
        "p233-white-lcms",
        "photos",
        "highlights",
        "enums",
        "records",
    ):
        copyfile(local / (stem + ".csv"), output / (stem + ".csv"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="extracted CI reports by artifact name")
    parser.add_argument(
        "--local", type=Path, required=True, help="x86-64 optional clients and local aggregates"
    )
    parser.add_argument("--control", type=Path, required=True, help="second desktop build reports")
    parser.add_argument(
        "--hosted", type=Path, required=True, help="browser outputs from CI WebCodecs module"
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    collect(args.root, args.local, args.control, args.hosted, args.output)
