#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify the two offline workflow artifacts without loading their libraries."""
import argparse
import csv
import json
from pathlib import Path
import re
import tarfile

from p14_candidates import digest, require, verify


def inspect(root, arch, machine, commit):
    image, image_id, platform = (root / 'base.txt').read_text().strip().split()
    require(platform == machine and image.startswith('ubuntu@sha256:') and
            all(re.fullmatch(r'[0-9a-f]{64}', h.split(':')[-1]) for h in (image, image_id)), 'base image')
    package_bytes = (root / 'packages.lock').read_bytes()
    packages = json.loads(package_bytes)
    require(packages['arch'] == machine and packages['version'] == '24.04', 'distribution')
    installed = {}
    for line in (root / 'installed.txt').read_text().splitlines():
        name, version, target = line.split()
        require(name not in installed and target in ('all', machine), name)
        installed[name] = version
    for item in packages['apt']:
        name, version = item.split('=', 1)
        require(installed.get(name) == version, item)
    files = {}
    for line in (root / 'inputs.sha256').read_text().splitlines():
        sha, name = line.split()
        require(name not in files and re.fullmatch(r'[0-9a-f]{64}', sha), name)
        files[name] = sha
    for name, sha in packages['archives'].items():
        require(files.get(name) == sha, name)
    debs = sum(name.endswith('.deb') for name in files)
    require(debs > 0 and any(name.endswith('InRelease') for name in files), 'missing repository snapshot')
    archive = root / f'libheif-rs-p13-linux-{arch}.tar.gz'
    row = verify(archive, arch, commit, p17=True)
    require((root / 'SDK.sha256').read_text().split() == [row[3], archive.name], 'archive digest')
    with tarfile.open(archive) as tar:
        require(tar.extractfile(f'{archive.name[:-7]}/packages.lock').read() == package_bytes, 'dependency lock')
    return [arch, commit, image, image_id, str(debs), str(len(installed)), str(len(packages['apt'])),
            digest(package_bytes), digest((root / 'inputs.sha256').read_bytes()),
            digest((root / 'installed.txt').read_bytes()), row[3], row[4], row[5]]


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('root', type=Path, help='directory with offline-sdk-{arch} subdirectories')
    cli.add_argument('--commit', required=True)
    cli.add_argument('--output', type=Path, required=True)
    args = cli.parse_args()
    rows = []
    for arch, machine in [('aarch64', 'arm64'), ('x86_64', 'amd64')]:
        root = args.root / ('offline-sdk-' + arch)
        rows.append(inspect(root, arch, machine, args.commit))
        for filename in ('installed.txt', 'inputs.sha256', 'packages.lock'):
            (args.output / f'{arch}-{filename}').write_bytes((root / filename).read_bytes())
    with (args.output / 'offline.csv').open('w') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow('arch commit image image_id debs installed pins lock_sha256 inputs_sha256 '
                        'installed_sha256 tar_sha256 library_sha256 stable_exports'.split())
        writer.writerows(rows)


if __name__ == '__main__':
    main()
