#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Force chroma filters on a fixed subset of the public decode corpus."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
from pathlib import Path

from compare import LIB, ROOT, TARGET, cases, require
from planes import Provider, digest, verdict


# Use the public manifests as the only source of paths and digests.
SAMPLES = {
    ('libheif', 'tests/data/clap_cropped.heic'),
    ('libheif', 'tests/data/with-alpha-512x512.heic'),
    *(('pillow-heif', f'tests/images/heif/{color}_{depth}__128x128.heif')
      for color, depth in product(('RGB', 'RGBA'), (8, 10, 12))),
    *(('imazen', f'testdata/features/{stem}.heic')
      for stem in ('bt709', 'bt2020pq', 'lossless', 'yuv422', 'yuv422_10bit')),
    *(('libavif', f'tests/data/{stem}.avif')
      for stem in ('colors-animated-12bpc-keyframes-0-2-3', 'colors-animated-8bpc',
                   'clop_irot_imor', 'colors_hdr_p3', 'colors_sdr_srgb')),
}
UP = {1: 'nearest', 2: 'bilinear'}
DOWN = {1: 'nearest', 2: 'average', 3: 'sharp-yuv'}
COLUMNS = ['set', 'source', 'path', 'format', 'upsampling', 'downsampling', 'original', 'rust',
           'result', 'differences', 'original_sha256', 'rust_sha256']


def requests():
    yield from product(('420', '422', '444'), UP, DOWN)
    # Downsampling is irrelevant to these RGB outputs. Leave it at average.
    yield from product(('rgb-planar', 'rgb8', 'rgba8', 'rgb-be', 'rgba-be', 'rgb-le', 'rgba-le'), UP, (2,))


def run(args):
    providers = [Provider(args, side) for side in ('original', 'rust')]
    seen = set()
    rows = []
    for group, source, name, path, checksum in cases(args):
        sample = (source, name)
        if sample not in SAMPLES:
            continue
        require(sample not in seen and digest(path) == checksum, f'duplicate or changed fixture {path}')
        seen.add(sample)
        for fmt, up, down in requests():
            request = f'force-{up}{down}-{fmt}'
            a, b = [lib.read(path, checksum, request) for lib in providers]
            result, diff = verdict(a, b)
            # Hash the entire observation, including channel names, layouts,
            # premultiplication, all visible row digests and any error codes.
            hashes = [sha256(record.text.encode()).hexdigest() for record in (a, b)]
            rows.append([group, source, name, fmt, UP[up], DOWN[down], a.status, b.status,
                         result, diff, *hashes])
    for lib in providers:
        lib.check()
    require(seen == SAMPLES and len(rows) == 18 * 32, 'incomplete filter matrix')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api/filters')
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--sharp', action='store_true', help='check a pair of SharpYUV-enabled providers')
    parser.add_argument('--reuse-original', action='store_true')
    parser.add_argument('--resume', action='store_true')
    args = parser.parse_args()
    require(not args.rust.samefile(args.original), 'expected two distinct libraries')
    rows = run(args)
    output = args.work / ('c-filters-sharp.csv' if args.sharp else 'c-filters.csv')
    golden = ROOT / 'docs' / ('p20' if args.sharp else '') / output.name
    if args.sharp:
        active = [r for r in rows if r[3] == '420' and r[5] == 'sharp-yuv']
        require(len(active) == 36 and all(r[8] == 'exact' for r in active), 'SharpYUV 4:2:0 differs')
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(COLUMNS)
        writer.writerows(rows)
    print(output.name, Counter(r[8] for r in rows))
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), f'{output.name} changed')


if __name__ == '__main__':
    main()
