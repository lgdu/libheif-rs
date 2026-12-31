#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Inspect the uploaded AAR or both XCFrameworks on an independent host."""

from argparse import ArgumentParser
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from p219_report import digest, require, write
from p219_sdks import mobile
from p225_apple import inspect


def check_archive(path, platform, revision, expected, prepared):
    require(re.fullmatch(r"[0-9a-f]{40}", revision) and
            (prepared / "COMMIT").read_text().strip() == revision, "wrong revision")
    checksum = expected.removeprefix("sha256:")
    require(re.fullmatch(r"[0-9a-f]{64}", checksum) and digest(path) == checksum,
            "digest differs from upload")
    with ZipFile(path) as z:
        require(len(z.namelist()) == len(set(z.namelist())) and z.testzip() is None,
                "invalid mobile archive")
        packages = sorted(n for n in z.namelist() if n.endswith((".aar", ".xcframework.zip")))
        require(len(packages) == {"android": 1, "ios": 2}[platform], "unexpected package count")
    return dict(platform=platform, commit=revision, artifact_sha256=checksum,
                bytes=path.stat().st_size, packages=len(packages))


def main():
    cli = ArgumentParser(description=__doc__)
    cli.add_argument("platform", choices=("android", "ios"))
    cli.add_argument("archive", type=Path)
    cli.add_argument("--prepared", required=True, type=Path)
    cli.add_argument("--output", required=True, type=Path)
    cli.add_argument("--revision", required=True)
    cli.add_argument("--digest", required=True)
    args = cli.parse_args()

    receipt = check_archive(args.archive, args.platform, args.revision, args.digest, args.prepared)
    args.output.mkdir(exist_ok=True, parents=True)
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        rows = list(mobile(folder, args.archive, args.platform, args.prepared))
        require(len(rows) == (4 if args.platform == "android" else 6), "missing library")
        if args.platform == "ios":
            write(args.output, "apple", inspect(args.archive, rows, folder))
        write(args.output, "sdks", rows)
        write(args.output, "receipt", [receipt])
        print(args.platform, len(rows), "libraries, 465 functions and one data object each")


if __name__ == "__main__":
    main()
