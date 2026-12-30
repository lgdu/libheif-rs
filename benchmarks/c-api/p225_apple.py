#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Account for the Apple platform load commands in each candidate binary and archive member."""

import argparse
from collections import Counter
from hashlib import sha256
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from p219_sdks import apple_slices, tool, unpack
from p219_report import read, require, write


def counts(text, platform, arch, form):
    records = re.split(r"^File: ", text, flags=re.M)[1:]
    require(records and (form == "static" or len(records) == 1), "wrong object count")
    tally = Counter()
    sim = platform == "ios-sim"
    for entry in records:
        filename = entry.splitlines()[0]
        require(
            re.findall(r"^Arch: (\S+)", entry, re.M) == [arch.replace("arm64", "aarch64")], "wrong CPU"
        )
        commands = re.findall(r"^  Cmd: (\S+)", entry, re.M)
        if not commands:
            # NASM/Yasm code has no Apple platform tag. Permit only those objects
            # in the Intel simulator archive, and count them independently.
            require(
                form == "static"
                and sim
                and arch == "x86_64"
                and filename.endswith((".obj)", ".asm.o)"))
                and "MinVersion" not in entry,
                "missing Apple platform",
            )
            tally["untagged_asm"] += 1
            continue
        version = re.findall(r"^  Version: (\S+)", entry, re.M)
        if commands == ["LC_VERSION_MIN_IPHONEOS"]:
            # The old load command has no simulator variant. x86_64 iOS is simulator only.
            require(
                form == "static" and sim == (arch == "x86_64") and version == ["10.0"],
                "unexpected legacy target",
            )
            tally["legacy_ios10"] += 1
        else:
            require(commands == ["LC_BUILD_VERSION"], "unexpected platform command")
            require(
                re.findall(r"^  Platform: (\S+)", entry, re.M) == ["iossimulator" if sim else "ios"]
                and version == ["14.0"],
                "wrong Apple target or deployment version",
            )
            tally["tagged_ios14"] += 1
    return dict(
        objects=len(records),
        **{key: tally[key] for key in ("tagged_ios14", "legacy_ios10", "untagged_asm")},
    )


def inspect(outer, sdks, work):
    ios = {(r["platform"], r["arch"], r["form"]): r for r in sdks if r["platform"] in {"ios", "ios-sim"}}
    with ZipFile(outer) as z:
        for form in ("shared", "static"):
            suffix = "dynamic" if form == "shared" else "static"
            (name,) = [n for n in z.namelist() if n.endswith(f"-ios-{suffix}.xcframework.zip")]
            package = work / f"{suffix}.zip"
            package_hash = unpack(z, name, package)
            with ZipFile(package) as sdk:
                lib = "libheif.framework/libheif" if form == "shared" else "libheif.a"
                for platform, target in (
                    ("ios", "ios-arm64"),
                    ("ios-sim", "ios-arm64_x86_64-simulator"),
                ):
                    binary = work / "payload"
                    unpack(sdk, f"libheif.xcframework/{target}/{lib}", binary)
                    data = binary.read_bytes()
                    slices = apple_slices(data) if platform == "ios-sim" else {"arm64": data}
                    for arch, body in sorted(slices.items()):
                        record = ios.pop((platform, arch, form))
                        digest = sha256(body).hexdigest()
                        require(
                            digest == record["sha256"] and package_hash == record["package_sha256"],
                            "SDK differs",
                        )
                        part = work / "slice"
                        part.write_bytes(body)
                        fields = counts(
                            tool("readobj", "--macho-version-min", part), platform, arch, form
                        )
                        yield dict(platform=platform, arch=arch, form=form, **fields, sha256=digest)
    require(not ios, "incomplete Apple coverage")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ios", type=Path, required=True)
    parser.add_argument(
        "--output", type=Path, required=True, help="directory containing verified sdks.csv"
    )
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        write(args.output, "apple", inspect(args.ios, read(args.output / "sdks.csv"), Path(directory)))
