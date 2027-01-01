#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Bind the four desktop SDKs and both independently inspected mobile SDKs to one commit."""

from argparse import ArgumentParser
from itertools import product
from pathlib import Path
import re
from shutil import copyfile
from tempfile import TemporaryDirectory

from p219_report import ARCHES, DOCS, digest, read, require, unique, write
from p219_sdks import desktop
import p23_artifacts

APPLE = (("ios", "arm64"), ("ios-sim", "arm64"), ("ios-sim", "x86_64"))
BOTH = ("shared", "static")


def from_audit(platform, folder, revision):
    (receipt,) = read(folder / "receipt.csv")
    expected = [("android", arch) for arch in ARCHES] if platform == "android" else APPLE
    types = {(*target, form) for target, form in product(expected, BOTH)}
    entries = read(folder / "sdks.csv")
    unique(entries, len(types), "platform arch form")
    require({(r["platform"], r["arch"], r["form"]) for r in entries} == types, "wrong mobile target")
    require(receipt["platform"] == platform and receipt["commit"] == revision and
            re.fullmatch("[0-9a-f]{64}", receipt["artifact_sha256"]) and int(receipt["bytes"]) > 0,
            "wrong mobile receipt")
    require(len({r["package_sha256"] for r in entries}) == int(receipt["packages"]) ==
            (1 if platform == "android" else 2), "wrong mobile package count")
    for row in entries:
        require(row["commit"] == revision and (row["functions"], row["objects"]) == ("465", "1")
                and row["link_codecs"] == row["on_demand"] == "none" and int(row["bytes"]) > 0
                and all(re.fullmatch("[0-9a-f]{64}", row[f]) for f in ("sha256", "package_sha256")),
                "incompatible library in mobile proof")
    if platform == "ios":
        objects = read(folder / "apple.csv")
        unique(objects, 6, "platform arch form")
        require({(r["platform"], r["arch"], r["form"], r["sha256"]) for r in entries} ==
                {(r["platform"], r["arch"], r["form"], r["sha256"]) for r in objects},
                "Apple slice inventory differs")
    return receipt, entries


def summarize(root, control, output, revision, version, *, archive_plugin_data=False):
    require(re.fullmatch("[0-9a-f]{40}", revision) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version),
            "require a full commit and version")
    output.mkdir(parents=True, exist_ok=True)
    p23_artifacts.packages(root, output)
    p23_artifacts.controls(root, control, output, p24=True)
    targets = [("macos-arm64", "macos", "arm64"), ("windows-x86_64-gnu", "windows", "x86_64")]
    with TemporaryDirectory() as tmp:
        work = Path(tmp)
        p23_artifacts.desktop(root, work)
        require(digest(work / "desktop.csv") == digest(DOCS / "p23/desktop.csv"),
                "historical clients changed")
        copyfile(work / "desktop.csv", output / "history.csv")
        libraries = []
        for arch in ARCHES:
            libraries.extend(desktop(work, root / f"sdk-{arch}.zip", "linux", arch, revision, version,
                                     archive_plugin_data=archive_plugin_data))
        for base in (root, control):
            records = []
            for name, platform, arch in targets:
                records.extend(desktop(work, base / f"sdk-{name}.zip", platform, arch, revision, version,
                                     archive_plugin_data=archive_plugin_data))
            require(len(records) == 5, "missing desktop SDK")
            if base == root:
                libraries.extend(records)
            else:
                write(output, "sdk-control", records)
        receipts = []
        for platform in ("android", "ios"):
            folder = root / f"mobile-{platform}-audit"
            receipt, rows = from_audit(platform, folder, revision)
            receipts.append(receipt)
            libraries.extend(rows)
        unique(libraries, 19, "platform arch form")
        write(output, "sdks", libraries)
        write(output, "mobile-receipts", receipts)
        copyfile(root / "mobile-ios-audit/apple.csv", output / "apple.csv")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="downloads and extracted subdirectories by artifact name")
    parser.add_argument("--control", type=Path, required=True, help="independent desktop build directory")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--version", default="0.3.0")
    parser.add_argument("--archive-plugin-data", action="store_true",
                   help="require the three plugin error objects in every desktop archive")
    args = parser.parse_args()
    summarize(args.root, args.control, args.output, args.revision, args.version,
              archive_plugin_data=args.archive_plugin_data)
