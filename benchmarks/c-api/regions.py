#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare crop and extraction on native primary planes from the two public manifests."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path

from author import run
from compare import TARGET, cases, require
from processing import save

HEADER = 'format source path sha256 status origin size extract_chroma extract_pixels crop_chroma crop_pixels'.split()


def collect(args, lib, output):
    with output.open('w') as dst:
        writer = csv.writer(dst, lineterminator='\n')
        writer.writerow(HEADER)
        for n, (fmt, source, name, path, digest) in enumerate(cases(args), 1):
            require(sha256(path.read_bytes()).hexdigest() == digest, f'changed {path}')
            data = run(args.work/'areas', lib, path).decode().strip().split(',')
            require(len(data) == 7, f'{name}: invalid observation {data}')
            writer.writerow([fmt, source, name, digest, *data])
            if n % 50 == 0:
                print(output.name, n, flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--original', type=Path)
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--heic', type=Path, default=TARGET/'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET/'avif-iso/official')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--merge-only', action='store_true', help='compare the two completed observations')
    args = parser.parse_args()
    if not args.merge_only and not (args.original or args.rust):
        parser.error('supply one or both providers')
    files = [args.work/f'{side}-areas.csv' for side in ('original', 'rust')]
    for lib, path in zip((args.original, args.rust), files):
        if lib:
            collect(args, lib, path)
    if not (args.original and args.rust) and not args.merge_only:
        require(not args.check, '--check requires both providers or --merge-only')
        return
    with files[0].open() as ref, files[1].open() as rust:
        rows = []
        for a, b in zip(csv.DictReader(ref), csv.DictReader(rust), strict=True):
            require(list(a.values())[:4] == list(b.values())[:4], 'manifest mismatch')
            if a['status'] == b['status'] == '0/0':
                require(a == b, f"region mismatch {a['path']}")
                verdict = 'exact'
            elif a['status'] != '0/0' and b['status'] != '0/0':
                verdict = 'both-rejected'
            else:
                verdict = 'only-rust' if b['status'] == '0/0' else 'only-original'
            ok = a if a['status'] == '0/0' else b
            rows.append([*list(a.values())[:4], verdict, a['status'], b['status'], *list(ok.values())[5:]])
        require(len(rows) == 357, 'incomplete manifests')
        require([(r[0], r[1], r[2], r[3]) for r in rows] ==
                [(fmt, source, name, digest) for fmt, source, name, _, digest in cases(args)],
                'unexpected manifest order or content')
        save(args, 'areas-public', [*HEADER[:4], 'result', 'original', 'rust', *HEADER[5:]], rows)


if __name__ == '__main__':
    main()
