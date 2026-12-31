#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the native P13 library distributions from two P24 Linux jobs.

A job uploads exactly one .tar.gz in a GitHub ZIP. Keep both ZIP receipts,
then compare the unmodified .tar.gz including its timestamps and every member.
"""

from argparse import ArgumentParser
import csv
from hashlib import sha256
import io
from pathlib import Path
import re
import tarfile
from zipfile import ZipFile


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def digest(data):
    return sha256(data).hexdigest()


def inspect(folder, arch, revision):
    artifact = "candidate-" + arch
    name = "libheif-rs-p13-linux-" + arch
    raw = (folder / f"{artifact}.zip").read_bytes()
    with ZipFile(io.BytesIO(raw)) as archive:
        require(archive.namelist() == [name + ".tar.gz"], artifact)
        payload = archive.read(name + ".tar.gz")
    with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as archive:
        entries = [m for m in archive if m.isfile()]
        require(all(m.name.startswith(name + "/") for m in entries), artifact)
        files = {m.name[len(name)+1:]: archive.extractfile(m).read() for m in entries}
    require(len(files) == len(entries), "duplicate package entry")
    commit = files["COMMIT"].decode("ascii").strip()
    require(commit == revision, "wrong source revision")
    checks = files["SHA256SUMS"].decode("utf-8").splitlines()
    expected = sorted(f"{digest(data)}  ./{key}" for key, data in files.items() if key != "SHA256SUMS")
    require(sorted(checks) == expected, "SHA256SUMS does not cover the package")
    return payload, dict(
        arch=arch, run_id=folder.name, revision=revision, artifact=artifact,
        bytes=len(raw), sha256=digest(raw), package_bytes=len(payload), package_sha256=digest(payload),
        files=len(files), shared_sha256=digest(files["lib/libheif.so.1"]),
        static_sha256=digest(files["lib/libheif.a"]),
    )


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path, help="first run directory, named after the run ID")
    parser.add_argument("repeat", type=Path, help="second run directory, named after the run ID")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    require(re.fullmatch("[0-9a-f]{40}", args.revision), "require full commit")
    require(args.first.name != args.repeat.name and args.first.name.isdecimal() and
            args.repeat.name.isdecimal(), "require two distinct run IDs")
    rows = []
    for arch in ("x86_64", "aarch64"):
        first, a = inspect(args.first, arch, args.revision)
        repeat, b = inspect(args.repeat, arch, args.revision)
        require(first == repeat, f"native distribution changed on {arch}")
        rows.extend([dict(phase="first", **a), dict(phase="repeat", **b)])
    with args.output.open("w", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
