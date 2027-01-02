#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare dated package resolution with P20's earlier independent offline rebuild."""
import argparse
import csv
import json
import re
import tomllib
from hashlib import sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / "docs/p20/offline.csv"
ARCHES = ("aarch64", "x86_64")
INPUTS = ("image", "image_id", "debs", "installed", "pins",
          "inputs_sha256", "installed_sha256", "stable_exports")
HASHES = ("archive", "shared", "static", "decoder", "discovery", "inputs", "manifest")


def read(path):
    with path.open() as handle:
        return list(csv.DictReader(handle))


SHARP_P20 = "3cd5f96d67e7a560e0f00bd73621c4e7042e58da"
SHARP_010 = "c76d2898ac275b73dda87be421ed7607d877a7f1"


def sharp_source(rev):
    return f'source = "git+https://github.com/lgdu/sharpyuv-rs.git?rev={rev}#{rev}"'.encode()


def cargo_digests(root):
    """Undo workspace version bumps and the reviewed SharpYUV release for P20 only."""
    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    version = workspace["package"]["version"]
    lock = (root / "Cargo.lock").read_bytes()
    # Keep the real digest for the SDK. Only this exact source line may
    # change in the historical comparison, never the package version or URL.
    historical = lock.replace(sharp_source(SHARP_010), sharp_source(SHARP_P20))
    for member in workspace["members"]:
        name = tomllib.loads((root / member / "Cargo.toml").read_text())["package"]["name"]
        header = f'[[package]]\nname = "{name}"\nversion = '.encode()
        current = header + f'"{version}"\n'.encode()
        if lock.count(current) != 1:
            raise ValueError(f"Expected one locked {name} at {version}")
        historical = historical.replace(current, header + b'"0.1.0"\n')
    return sha256(lock).hexdigest(), sha256(historical).hexdigest()


def check_lock(data, old, current, cargo):
    # Keep the actual build digest in offline.csv. Only the comparison with
    # P20 uses the original versions and external pins.
    actual, historical = cargo
    if sha256(data).hexdigest() != current or json.loads(data).get("cargo_lock") != actual:
        raise ValueError("SDK lock does not match the build and checkout")
    field = f'"cargo_lock": "{actual}"'.encode()
    if data.count(field) != 1:
        raise ValueError("Expected a single Cargo lock digest")
    baseline = data.replace(field, f'"cargo_lock": "{historical}"'.encode())
    if sha256(baseline).hexdigest() != old:
        raise ValueError("Package or Cargo dependencies differ from P20")


def check_snapshot(before, now, default, commit, report):
    cargo = cargo_digests(ROOT)
    for rows in before, now, default:
        if sorted(row["arch"] for row in rows) != list(ARCHES):
            raise ValueError("Missing or duplicate architecture")
    for arch in ARCHES:
        old, current, release = [
            next(row for row in table if row["arch"] == arch) for table in (before, now, default)
        ]
        if old["commit"] == commit or current["commit"] != commit or release["commit"] != commit:
            raise ValueError(f"{arch} unexpected revisions")
        for field in INPUTS:
            if old[field] != current[field]:
                raise ValueError(f"{arch} changed snapshot field {field}")
        check_lock((report / f"{arch}-packages.lock").read_bytes(),
                   old["lock_sha256"], current["lock_sha256"], cargo)
        if "466" != current["stable_exports"]:
            raise ValueError(f"{arch} changed C ABI")
        if any(not re.fullmatch("[0-9a-f]{64}", release[field]) for field in HASHES):
            raise ValueError(f"{arch} incomplete SDK digests")
        if len({release[field] for field in HASHES}) != len(HASHES):
            raise ValueError(f"{arch} unexpected duplicate binary or manifest")
        if release["archive"] == current["tar_sha256"] or release["shared"] == current["library_sha256"]:
            raise ValueError(f"{arch} expected distinct upstream and bundled decoder SDKs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--commit", required=True)
    args = parser.parse_args()
    rows = []
    for arch in ARCHES:
        row, = read(args.root / f"{arch}-default-sdk.csv")
        if row["arch"] != arch:
            raise ValueError("Wrong architecture")
        recorded = (args.root / f"{arch}-discovery.sha256").read_text().split()
        if recorded != [row["discovery"], "target/release/libheif.so"]:
            raise ValueError(f"{arch} plugin discovery hash differs from the SDK record")
        rows.append(row)
    check_snapshot(read(BASELINE), read(args.root / "offline.csv"), rows, args.commit, args.root)
    with (args.root / "default-sdk.csv").open("w") as out:
        writer = csv.DictWriter(out, fieldnames=("arch", "commit", *HASHES), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
