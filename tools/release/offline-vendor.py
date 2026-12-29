#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Copy only the locked packages Cargo actually resolved in a read-only snapshot."""
import argparse
import hashlib
import json
import shutil
import subprocess
from pathlib import Path


def copy_packages(vendor, destination):
    # cargo vendor normally consults the original registry and git cache.
    # Snapshot builds have neither. Cargo metadata uses our directory sources.
    packages = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--offline", "--locked", "--format-version=1"]
    ))["packages"]
    vendor = vendor.resolve(strict=True)
    destination.mkdir()
    for pkg in packages:
        if pkg["source"] is None:
            continue
        name = f"{pkg['name']}-{pkg['version']}"
        src = Path(pkg["manifest_path"]).resolve(strict=True).parent
        if src != vendor / name:
            raise ValueError(f"{name} was not built from the supplied versioned directory")
        index = src / ".cargo-checksum.json"
        files = json.loads(index.read_bytes())["files"]
        out = destination / name
        out.mkdir()
        for filename, expected in files.items():
            path = src / filename
            if not path.is_relative_to(src) or path.resolve(strict=True) != path:
                raise ValueError(f"Unexpected vendored path {path}")
            target = out / filename
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(path, target)
            if hashlib.sha256(target.read_bytes()).hexdigest() != expected:
                raise ValueError(f"Source mismatch in {name} for {filename}")
        shutil.copy(index, out / index.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("vendor", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    copy_packages(args.vendor, args.destination)
