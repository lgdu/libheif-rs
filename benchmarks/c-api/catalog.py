#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay original-header C and C++ clients, with each provider in a fresh process."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess

from compare import LIB, ROOT, TARGET, cases, require

KEY = ['set', 'source', 'path']
CLIENTS = {
    'profiles': ['read', 'handle-profile', 'handle-hdr', 'image-profile', 'image-hdr'],
    'metadata': ['items', 'properties', 'metadata'],
    'relations': ['thumbnails', 'auxiliary', 'depth', 'grid'],
    'consumer': ['cpp', 'gain'],
}


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def run(client, library, path, mode='native'):
    env = dict(os.environ, LD_BIND_NOW='1', HEIF_PROFILE_MODE=mode)
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent), env.get('LD_LIBRARY_PATH')]))
    result = subprocess.run([client, library, path], env=env, text=True, capture_output=True, timeout=180)
    require(result.returncode == 0, f'{client.name} {path} {result.returncode}: {result.stderr[-500:]}')
    lines = [line.partition(',') for line in result.stdout.splitlines()]
    if client.name == 'relations' and len(lines) == 1 and lines[0][0] == 'read':
        return ['read,' + lines[0][2]] * len(CLIENTS['relations'])
    require([line[0] for line in lines] == CLIENTS[client.name] and all(line[1] for line in lines),
            f'unexpected {client.name} output for {path}: {result.stdout[:200]}')
    return [line[2] for line in lines]


def collect(args, entries, name, side, library):
    library = library.absolute()
    client = args.work / name
    identity = [digest(client), digest(library), args.mode]
    columns = KEY + CLIENTS[name]
    output = args.work / f'{side}-{name}.csv'
    if (side == 'original' and args.reuse_original) or (side == 'rust' and args.reuse_rust):
        with output.open() as stream:
            hashes, fields, *rows = csv.reader(stream)
        require(identity == hashes and columns == fields, f'{name} {side} binary changed')
        require(all(len(r) == len(columns) for r in rows), f'incomplete {name} record')
        return rows

    def read(entry):
        group, source, key, path, _ = entry
        return [group, source, key, *run(client, library, path, args.mode)]

    with ThreadPoolExecutor(max_workers=args.jobs) as pool, output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerows([identity, columns])
        rows = []
        for row in pool.map(read, entries):
            rows.append(row)
            writer.writerow(row)
            if len(rows) % 50 == 0:
                stream.flush()
                print(side, name, len(rows), flush=True)
        require(identity[:2] == [digest(client), digest(library)], f'{name} binaries changed')
    print(side, name, len(rows), flush=True)
    return rows


def observations(row):
    counts = [row[k].split(',')[0] for k in CLIENTS['metadata']]
    counts += [row[k].split()[0] if row['read'] == '0/0' else '-1'
               for k in ('thumbnails', 'auxiliary', 'depth')]
    grid = row['grid'].split()
    tiling = grid[2] if len(grid) > 2 and grid[0] == '0/0' else '-'
    profile = row['handle-profile'].partition(',')[0]
    image = row['image-profile']
    decoded = 'ok' if ',' in image and not image.startswith('decode,') else image.split(',')[-1]
    _, marker, main = row['cpp'].partition(' main ')
    if marker and not main.startswith('decode='):
        cpp = 'ok'
    else:
        cpp = row['cpp'].split('=')[-1]
    maps = [str(row['gain'].count(k)) for k in (' ISO=', ' Apple=')]
    return [row['read'], decoded, cpp, *counts, tiling, profile, *maps]


def summarize(args, fields, original, rust):
    keys = 'read native cpp items properties metadata thumbnails auxiliary depth tiling profile iso apple'.split()
    output = args.work / 'c-catalog.csv'
    totals = Counter()
    with output.open('w', newline='') as stream:
        table = csv.writer(stream, lineterminator='\n')
        table.writerow(KEY + ['result', 'differences'] +
                       [side + '_' + k for side in ('original', 'rust') for k in [*keys, 'sha256']])
        for a, b in zip(original, rust, strict=True):
            diff = [k for k, x, y in zip(fields, a, b, strict=True) if x != y]
            left, right = (observations(dict(zip(fields, row, strict=True))) for row in (a, b))
            ok = (left[2] == 'ok', right[2] == 'ok')
            if all(ok):
                result = 'different' if diff else 'exact'
            elif any(ok):
                result = 'only-original' if ok[0] else 'only-rust'
            else:
                result = 'different-rejection' if diff else 'same-rejection'
            totals[(a[0], result)] += 1

            def signature(row):
                return sha256(b'\0'.join(x.encode() for x in row[len(KEY):])).hexdigest()

            table.writerow(a[:len(KEY)] + [result, '|'.join(diff), *left, signature(a), *right, signature(b)])
    print(totals)
    if args.check:
        require(output.read_bytes() == (ROOT / 'docs' / output.name).read_bytes(), 'C/C++ catalog changed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--client', choices=CLIENTS)
    parser.add_argument('--mode', choices=('native', 'rgb', 'explicit', 'passthrough'), default='native')
    parser.add_argument('--jobs', type=int, default=1)
    parser.add_argument('--reuse-original', action='store_true')
    parser.add_argument('--reuse-rust', action='store_true')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(args.jobs > 0, 'need a positive job count')
    require(not args.check or (args.rust and not args.client and args.mode == 'native'), 'need full results')
    if args.rust:
        require(not args.rust.samefile(args.original), 'expected two distinct providers')
    entries = list(cases(args))
    for _, _, _, path, signature in entries:
        require(digest(path) == signature, f'input changed: {path}')
    original = [list(entry[:3]) for entry in entries]
    rust = [list(entry[:3]) for entry in entries]
    fields = list(KEY)
    for name in ([args.client] if args.client else CLIENTS):
        fields.extend(CLIENTS[name])
        for side, dest, library in [('original', original, args.original), ('rust', rust, args.rust)]:
            if not library:
                continue
            src = collect(args, entries, name, side, library)
            for target, row in zip(dest, src, strict=True):
                require(target[:3] == row[:3], 'changed sample order')
                target.extend(row[3:])
        if args.rust:
            for i, key in enumerate(fields[-len(CLIENTS[name]):], len(fields) - len(CLIENTS[name])):
                print(key, sum(a[i] != b[i] for a, b in zip(original, rust)), 'differences')
    if args.rust and not args.client:
        summarize(args, fields, original, rust)


if __name__ == '__main__':
    main()
