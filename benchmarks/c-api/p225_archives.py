#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify original workflow ZIPs locally, before extraction. No credentials or network required."""

import argparse
import csv
import io
from hashlib import sha256
from pathlib import Path
import re
from zipfile import ZipFile

from p219_report import ARCHES, DOCS, read, require


def digest(stream):
    h = sha256()
    while data := stream.read(1024 * 1024):
        h.update(data)
    return h.hexdigest()


def locate(roots, row):
    run, name = row["run_id"], row["artifact"]
    require(
        run.isdecimal() and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", name),
        "invalid artifact identifier",
    )
    matches = [
        root / run / (name + ".zip") for root in roots if (root / run / (name + ".zip")).is_file()
    ]
    require(len(matches) == 1, f"need one archive for {run}/{name}")
    path = matches[0]
    require(path.stat().st_size == int(row["bytes"]), f"size changed: {name}")
    with path.open("rb") as source:
        require(digest(source) == row["sha256"], f"SHA-256 mismatch: {name}")
    return path


def members(path):
    hashes = {}
    with ZipFile(path) as archive:
        for item in archive.infolist():
            require(item.filename not in hashes, f"repeated member: {item.filename}")
            with archive.open(item) as stream:
                hashes[item.filename] = digest(stream)
    return hashes


def checked_remotely(owner, row, audit, reports, revision):
    """Bind the independently downloaded proof to the API digest and SDK rows."""
    with ZipFile(audit) as z:
        def rows(name):
            require(z.namelist().count(name) == 1, f"missing or repeated {name}")
            return list(csv.DictReader(io.StringIO(z.read(name).decode())))

        (receipt,) = rows("receipt.csv")
        kinds = ("ios", "ios-sim") if owner == "ios" else ("android",)
        packages = [r for r in read(reports / "sdks.csv") if r["platform"] in kinds]
        require(packages and rows("sdks.csv") == packages, "changed mobile library records")
        require(receipt["platform"] == owner and receipt["commit"] == revision and
                receipt["artifact_sha256"] == row["sha256"] and receipt["bytes"] == row["bytes"]
                and row["digest_source"] == "hosted" and
                receipt in read(reports / "mobile-receipts.csv"), "wrong mobile archive receipt")
        if owner == "ios":
            require(rows("apple.csv") == read(reports / "apple.csv"), "different Apple slices")
        hashes = sorted({r["package_sha256"] for r in packages})
        require(len(hashes) == int(receipt["packages"]) == (1 if owner == "android" else 2),
                "missing inspected mobile SDK")
        return {f"{owner}-{i}": h for i, h in enumerate(hashes)}


def player_archives(roots, reports):
    """Verify P24's additional runs without replacing any primary result."""
    tagged = {}
    for row in read(reports / "player-runs.csv"):
        phase, arch = row["phase"], row["arch"]
        require(phase in ("first", "repeat", "preflight", "paired") and arch in ARCHES,
                "unexpected player source")
        require((phase, arch) not in tagged, "duplicate player report")
        tagged[phase, arch] = row["run_id"]
        paired = phase == "paired"
        require(row["artifact"] == ("player-" if paired else "reports-") + arch, "wrong report")
        path = "tail.csv" if paired else "p23/p232-entry.csv"
        table = members(locate(roots, row))
        require(row["path"] == path and table.get(path) == row["table_sha256"], "wrong player data")
        if not paired:
            with (reports.parent / "p23/p232-players.csv").open("rb") as stream:
                require(table.get("p23/p232-players.csv") == digest(stream), "sequential playback changed")
        if phase in ("first", "repeat"):
            require(table.get("p24-gst-entry.csv") == row["cold_sha256"], "cold trial data changed")
    require(len(tagged) == 4 * len(ARCHES), "incomplete player history")
    for arch in ARCHES:
        payloads = []
        for row in read(reports / "linux-rebuilds.csv"):
            if row["arch"] == arch:
                require(row["phase"] in ("first", "repeat") and row["artifact"] == "candidate-" + arch and
                        tagged[row["phase"], arch] == row["run_id"], "wrong candidate for player job")
                expected = {f"libheif-rs-p13-linux-{arch}.tar.gz": row["package_sha256"]}
                require(members(locate(roots, row)) == expected, "candidate package changed")
                payloads.append((row["phase"], row["package_sha256"]))
        require(len(payloads) == 2 and {r[0] for r in payloads} == {"first", "repeat"} and
                payloads[0][1] == payloads[1][1], "inconsistent candidate pair")
    print("8 player reports and 4 native candidate archives verified, including overlapping primary runs")


def desktop_rebuilds(extra, bundles, reports, revision):
    """Bind each payload to its own platform and build, including repeated filenames."""
    targets = {
        ("macos", "arm64"): ("macos-arm64", ("shared", "static", "framework")),
        ("windows", "x86_64"): ("windows-x86_64-gnu", ("shared", "static")),
    }
    names = {}
    for target, (tag, _) in targets.items():
        matches = [p for p in bundles if p.endswith(f"-{tag}-sdk.tar.gz")]
        require(len(matches) == 1, f"expected a single SDK for {tag}")
        names[target] = matches[0]

    for name, payloads in {"desktop-sdk": bundles, **extra}.items():
        if name == "desktop-sdk":
            records = [r for r in read(reports / "sdks.csv") if r["platform"] in ("macos", "windows")]
        else:
            require(payloads.keys() == set(names.values()), f"{name} package names changed")
            records = read(reports / (name.replace("desktop-", "sdk-") + ".csv"))
        expected = {
            (platform, arch, form, payloads[names[platform, arch]], revision)
            for (platform, arch), (_, forms) in targets.items()
            for form in forms
        }
        observed = {(r["platform"], r["arch"], r["form"], r["package_sha256"], r["commit"])
                    for r in records}
        require(len(records) == len(expected) and observed == expected,
                f"{name} build differs from tested binaries")


def verify(roots, reports, *, hosted_mobile=False):
    runs = read(reports / "workflows.csv")
    owners = {r["run_id"]: r["purpose"] for r in runs if r["conclusion"] == "success"}
    require(
        len(owners) == len(runs) and len({r["revision"] for r in runs}) == 1,
        "inconsistent workflow runs",
    )
    packages = read(reports / "sdks.csv")
    require({p["commit"] for p in packages} == {runs[0]["revision"]}, "SDK commit differs from workflow")
    inventory, remote = {}, {}
    for row in read(reports / "artifacts.csv"):
        name = row["artifact"]
        purpose = owners[row["run_id"]]
        key = purpose, name
        require(key not in inventory and key not in remote, f"ambiguous artifact name: {name}")
        if hosted_mobile and purpose in ("android", "ios") and name == f"mobile-{purpose}-candidate":
            remote[key] = row
        else:
            inventory[key] = locate(roots, row)
    if hosted_mobile:
        require({owner for owner, _ in remote} == {"android", "ios"}, "missing hosted SDK receipt")
    require(
        {owner for owner, _ in inventory} == set(owners.values()) - {"ci"},
        "missing workflow output",
    )

    # An archive upload may use different ZIP timestamps or entry order.
    for arch in ARCHES:
        first, second = (
            members(inventory["offline-sdk", f"{prefix}-sdk-{arch}"]) for prefix in ("first", "second")
        )
        require(first == second and len(first) == 12, f"offline build changed: {arch}")
        (release,) = [
            v for k, v in first.items() if k.startswith("release/") and k.endswith("-sdk.tar.gz")
        ]
        (row,) = [r for r in read(reports / "default-sdk.csv") if r["arch"] == arch]
        require(
            release == row["archive"] and row["commit"] == runs[0]["revision"], "offline SDK mismatch"
        )

    bundles = {}
    for (owner, _), row in remote.items():
        archive = inventory.get((owner, "mobile-" + owner + "-audit"))
        require(archive is not None, f"missing audit for {owner}")
        bundles.update(checked_remotely(owner, row, archive, reports, runs[0]["revision"]))
    extra = {key: {} for key in ("desktop-control", "desktop-repeat") if key in owners.values()}
    for (owner, _), path in inventory.items():
        if owner in ("linux-sdk", "desktop-sdk", "android", "ios") or owner in extra:
            target = extra.get(owner, bundles)
            for name, checksum in members(path).items():
                if name.endswith(("-sdk.tar.gz", ".aar", ".xcframework.zip")):
                    require(name not in target, f"duplicate package: {name}")
                    target[name] = checksum
    desktop_rebuilds(extra, bundles, reports, runs[0]["revision"])
    require(
        len(bundles) == 7 and set(bundles.values()) == {r["package_sha256"] for r in packages},
        "package set differs from tested binaries",
    )
    print(
        len(inventory),
        "local archives,", len(remote), "hosted mobile checks,",
        len(bundles),
        "packages, two identical offline rebuilds per architecture",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("roots", nargs="+", type=Path, help="parents of <run id>/<artifact>.zip")
    parser.add_argument("--reports", type=Path, default=DOCS / "p22")
    parser.add_argument("--hosted-mobile", action="store_true",
                        help="use the two independent candidate upload checks for the mobile ZIPs")
    parser.add_argument("--player-runs", action="store_true",
                        help="also verify the separate P24 player and Linux rebuild receipts")
    args = parser.parse_args()
    verify(args.roots, args.reports, hosted_mobile=args.hosted_mobile)
    if args.player_runs:
        player_archives(args.roots, args.reports)
