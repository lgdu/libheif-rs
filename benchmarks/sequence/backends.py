#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay the optional decoder plugins without changing the P10 default reports."""

import argparse
import csv
from hashlib import sha256
from itertools import product
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from interop import ROOT, require
from profiles import save

sys.path.insert(0, str(ROOT / 'benchmarks/heic-public'))
from corpus import manifest, prepare  # noqa: E402

PLUGINS = [('avif', 'aom'), ('avif', 'ffmpeg'), ('heic', 'ffmpeg')]


def read(worker, *args, cwd=None):
    proc = subprocess.run([worker, *map(str, args)], capture_output=True, timeout=120, cwd=cwd)
    require(proc.returncode == 0, (args, proc.returncode, proc.stderr[-480:]))
    return proc.stdout


def run_oracle(args, folder):
    worker = args.work / 'backend-worker'
    read(worker, 'generate', cwd=folder)
    read(
        args.work / 'backend-reference',
        'export pinned*',
        '-r',
        'junit',
        '-o',
        args.work / 'fixtures.xml',
        cwd=folder,
    )
    for name, expected in [('upstream', 3), ('fixtures', 1)]:
        root = ElementTree.parse(args.work / (name + '.xml')).find('testsuite')
        require(all(root.get(k) == '0' for k in ('errors', 'failures', 'skipped')), name)
        require(len(root.findall('testcase')) == expected, name)
    rows = []
    for fmt, plugin in PLUGINS:
        info = read(worker, 'info', fmt, plugin, 1).decode().split()
        print(fmt, plugin, *info, flush=True)
        for threads in [1, 4]:
            for bits in (8, 10, 12):
                file = folder / f'still-{bits}.{fmt}'
                actual = read(worker, 'still', fmt, plugin, threads, file)
                original = Path(f'{file}.{plugin}.{threads}.0').read_bytes()
                require(
                    actual == original == file.with_suffix('.yuv').read_bytes(),
                    (file.name, plugin, threads),
                )
                rows.append(
                    [
                        fmt,
                        plugin,
                        *info,
                        threads,
                        'still',
                        bits,
                        '',
                        '',
                        1,
                        '',
                        'same',
                        sha256(actual).hexdigest(),
                    ]
                )
            for layout, plays, raw in product(('short', 'inter', 'same', 'switch'), (1, 2), (0, 1)):
                file = folder / f'{layout}-{plays}.{fmt}'
                actual = read(worker, 'read', fmt, plugin, threads, file, raw)
                original = Path(f'{file}.{plugin}.{threads}.{raw}').read_bytes()
                expected = ([100] if layout == 'short' else [100, 250, 400]) * (1 if raw else plays)
                size = 6144 + 4
                require(len(actual) == len(expected) * size, (file.name, raw, len(actual)))
                times = [struct.unpack_from('<I', actual, i)[0] for i in range(0, len(actual), size)]
                require(
                    times == expected and actual == original,
                    (fmt, plugin, layout, plays, raw, threads, times),
                )
                rows.append(
                    [
                        fmt,
                        plugin,
                        *info,
                        threads,
                        layout,
                        8,
                        plays,
                        raw,
                        len(times),
                        ' '.join(map(str, times)),
                        'same',
                        sha256(actual).hexdigest(),
                    ]
                )
    require(len(rows) == 114, 'interop count')
    save(
        args.work,
        'decoder-interop',
        'format backend implementation version threads case bits plays ignore_edits frames durations native_and_time sha256',
        rows,
        args.check,
    )
    print(len(rows), 'comparisons,', sum(r[9] for r in rows), 'pictures')


def samples(args, fmt):
    if fmt == 'heic':
        for row, file in prepare(manifest(), args.heic, False):
            yield row['source'], row['path'], file
        return
    groups = json.loads((ROOT / 'benchmarks/avif-gain/official.json').read_text())
    for repo, group in groups.items():
        for path, digest in group['samples'].items():
            file = args.avif / repo / path
            require(sha256(file.read_bytes()).hexdigest() == digest, path)
            yield repo, path, file


def differences(args, rows):
    probes = []
    for fmt, plugin, repo, name, status, _ in rows:
        if status != 'default-only':
            continue
        path = (
            args.avif / repo / name
            if fmt == 'avif'
            else dict(((r, n), f) for r, n, f in samples(args, 'heic'))[repo, name]
        )
        with TemporaryDirectory(dir=args.work) as tmp:
            folder = Path(tmp)
            (folder / 'sample').symlink_to(path.resolve())
            (folder / 'plugin').write_text(plugin)
            read(args.work / 'backend-reference', 'probe optional*', cwd=folder)
            result, first, second = (folder / 'result').read_text().split()
            probes.append([fmt, plugin, repo, name, result, first, second])
    save(
        args.work,
        'decoder-differences',
        'format backend repository path libheif width_or_code height_or_subcode',
        probes,
        args.check,
    )


def public(args):
    worker = args.work / 'backend-worker'
    with (ROOT / 'docs/avif-tracks.csv').open() as f:
        tracks = {(r['repository'], r['path']) for r in csv.DictReader(f)}
    tracks.add(('heic.fyi', 'image-sequence.heics'))
    rows = []
    animations = []
    for fmt in ('heic', 'avif'):
        for repo, name, path in samples(args, fmt):
            for codec, plugin in PLUGINS:
                if codec != fmt:
                    continue
                result, reason = (
                    read(worker, 'scan', fmt, plugin, 1, path).decode().rstrip('\n').split('\t')
                )
                rows.append([fmt, plugin, repo, name, result, reason])
                if result not in ('same', 'both-rejected'):
                    print(*rows[-1], flush=True)
                if (repo, name) in tracks:
                    for threads in (1, 4):
                        count, end = read(worker, 'track', fmt, plugin, threads, path, 0).decode().split()
                        animations.append([fmt, plugin, repo, name, threads, count, end, 'same'])
                if len(rows) % 50 == 0:
                    print(len(rows), 'paths x decoder checked', flush=True)
    require(len(rows) == 608 and len(animations) == 46, 'inventory')
    save(
        args.work,
        'decoder-public',
        'format backend repository path result alternative_error',
        rows,
        args.check,
    )
    save(
        args.work,
        'decoder-tracks',
        'format backend repository path threads frames end pixels_and_time',
        animations,
        args.check,
    )
    differences(args, rows)
    print(len(rows), 'stills,', len(animations), 'tracks')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/decoder-backends')
    parser.add_argument('--heic', type=Path, default=ROOT / 'target/heic-public/data')
    parser.add_argument('--avif', type=Path, default=ROOT / 'target/avif-iso/official')
    parser.add_argument('--public', action='store_true', help='also replay locally cached public samples')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    args.work = args.work.resolve()
    with TemporaryDirectory(dir=args.work) as tmp:
        run_oracle(args, Path(tmp))
    if args.public:
        public(args)


if __name__ == '__main__':
    main()
