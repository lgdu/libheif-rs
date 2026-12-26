#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run both original-header reader versions and compare with memory decoding."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess

from compare import GOLDEN, LIB, ROOT, TARGET, VALUES, cases, require

KEY = 'set source path'.split()
FIELDS = KEY + 'status warnings sha256 v1_meta v1_total v2_meta v2_total v2_ranges'.split()


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def read(client, library, entry):
    group, source, key, path, signature = entry
    require(digest(path) == signature, f'input changed: {path}')
    env = dict(os.environ, LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent), env.get('LD_LIBRARY_PATH')]))
    observations = []
    sizes = []
    for version in ('1', '2'):
        cmd = [client, library, path, version]
        result = subprocess.run(cmd, env=env, text=True, capture_output=True, timeout=180)
        require(result.returncode == 0, f'{path} v{version}: {result.returncode} {result.stderr[-400:]}')
        image, info = result.stdout.splitlines()
        reads, meta, total, ranges, warnings = info.split(',')
        require(int(reads) >= 0 and 0 <= int(meta) <= int(total), f'bad I/O counters {path}')
        require(version == '2' or int(ranges) == 0, f'unexpected v1 range callback: {path}')
        sizes.extend([meta, total])
        observations.append((image, warnings))
    require(observations[0] == observations[1], f'v1 vs v2 {path}: {observations}')
    image, warnings = observations[0]
    fields = image.split(',')
    if fields[0] == 'ok':
        require(len(fields) == len(VALUES) - 2 and len(fields[-1]) == 64, f'invalid image {path}')
    else:
        require(fields[0] in ('read', 'id', 'handle', 'decode') and len(fields) == 3, f'bad error {path}')
    return [group, source, key, image, warnings, fields[-1] if fields[0] == 'ok' else '', *sizes, ranges]


def collect(args, library, side):
    client = args.work / 'stream'
    library = library.absolute()
    path = args.work / f'{side}-stream.csv'
    identity = [digest(client), digest(library)]
    if side == 'original' and args.reuse_original:
        with path.open() as stream:
            header, columns, *rows = csv.reader(stream)
        require(header == identity and columns == FIELDS, 'reference binary changed')
        return rows
    entries = list(cases(args))
    with ThreadPoolExecutor(max_workers=args.jobs) as pool, path.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerows([identity, FIELDS])
        rows = []
        for row in pool.map(lambda entry: read(client, library, entry), entries):
            rows.append(row)
            writer.writerow(row)
            if len(rows) % 25 == 0:
                print(side, len(rows), flush=True)
                stream.flush()
        require(identity == [digest(client), digest(library)], 'binaries changed during test')
    print(side, Counter((r[3].split(',')[0], r[4]) for r in rows))
    return rows


def memory_record(row, provider):
    f = [row[provider + '_' + k] for k in VALUES]
    return ','.join([f[0], *f[3:]] if f[0] == 'ok' else f[:3])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--jobs', type=int, default=1)
    parser.add_argument('--reuse-original', action='store_true')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(args.jobs >= 1 and (args.rust or not args.check), 'bad jobs or missing second library')
    if args.rust:
        require(not args.rust.samefile(args.original), 'expected different providers')
    original = collect(args, args.original, 'original')
    if not args.rust:
        return
    rust = collect(args, args.rust, 'rust')
    with GOLDEN.open() as stream:
        memory = list(csv.DictReader(stream))
    require(len(memory) == 357, 'incomplete baseline')
    rows = []
    for a, b, m in zip(original, rust, memory, strict=True):
        require(a[:3] == b[:3] == [m[k] for k in KEY], 'input order changed')
        same = [side[3] == memory_record(m, label) for side, label in ((a, 'original'), (b, 'rust'))]
        def state(r):
            return 'ok' if r[5] else r[3].replace(',', '/')
        status = 'exact' if a[3] == b[3] and a[5] else 'both-rejected' if not a[5] and not b[5] else (
            'only-rust' if not a[5] else 'only-original' if not b[5] else 'different')
        rows.append([*a[:3], status, state(a), state(b), *map(int, same), a[4], b[4], a[5], b[5]])
    columns = KEY + ('result original rust original_matches_memory rust_matches_memory '
                     'original_warnings rust_warnings original_sha256 rust_sha256').split()
    output = args.work / 'c-stream.csv'
    golden = ROOT / 'docs' / output.name
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(columns)
        writer.writerows(rows)
    print(Counter((r[0], r[3]) for r in rows))
    print('warning differences', sum(r[8] != r[9] for r in rows))
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), 'reader or warning results changed')


if __name__ == '__main__':
    main()
