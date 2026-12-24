#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Losslessly re-encode complete animation tracks from the two public corpora."""
import argparse
import csv
from hashlib import sha256
import io
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory

from interop import ROOT, require, run
from composition import cover, timings

BASELINE = ROOT / 'docs/sequence-reencode.csv'


def cases(args):
    with (ROOT / 'docs/heic-sequence.csv').open() as f:
        yield 'heic', args.heic_data / 'heic.fyi/image-sequence.heics', list(csv.DictReader(f))
    with (ROOT / 'docs/avif-sequence.csv').open() as f:
        rows = [r for r in csv.DictReader(f) if r['repository'] == 'av1-avif']
    for name in ('Chimera', 'alpha-video'):
        clip = [r for r in rows if r['clip'] == name]
        yield 'avif', args.avif_data / 'av1-avif' / clip[0]['path'], clip


def compare(work, codec, file, rows):
    first = rows[0]
    alpha = bool(first.get('alpha_sha256'))
    w, h, depth, scale = (int(first[key]) for key in ('width', 'height', 'bits', 'timescale'))
    yuv = w * h * 3 // 2 * (1 if depth == 8 else 2)
    coverage = w * h * (1 if depth == 8 else 2) if alpha else 0
    for threads in (1, 4):
        for reader in ('rust', 'reference'):
            r = run(work / reader, 'read', codec, file, depth, int(alpha), threads)
            data = io.BytesIO(r.stdout)
            require(data.readline() == f'{w} {h} {scale} {scale} 1\n'.encode(), 'header mismatch')
            pts = 0
            for i, row in enumerate(rows):
                dt, = struct.unpack('<I', data.read(4))
                where = f'{file.name} {reader}, {threads} threads, frame {i}'
                require((pts, dt) == (int(row['pts']), int(row['duration'])), f'timing at {where}')
                require(sha256(data.read(yuv)).hexdigest() == row['yuv_sha256'], f'YUV at {where}')
                if alpha:
                    require(sha256(data.read(coverage)).hexdigest() == row['alpha_sha256'], f'Alpha at {where}')
                pts += dt
            require(not data.read(1), 'extra frames')
    return [file.name, codec, w, h, depth, len(rows), pts, scale, 'exact', 'exact' if alpha else 'n/a',
            'exact', '1 4', 4 * len(rows)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--heic-data', type=Path, default=ROOT / 'target/heic-public/data')
    ap.add_argument('--avif-data', type=Path, required=True)
    ap.add_argument('--check', action='store_true')
    ap.add_argument('--with-cover', action='store_true',
                    help='add a synthetic primary still and enable HEVC B pictures')
    args = ap.parse_args()
    require(sys.byteorder == 'little', 'reference plane worker requires a little-endian host')
    report = io.StringIO()
    out = csv.writer(report, lineterminator='\n')
    baseline = BASELINE.with_name('sequence-public-cover.csv') if args.with_cover else BASELINE
    header = ['source', 'codec', 'width', 'height', 'bits', 'frames', 'duration', 'timescale',
              'yuv', 'alpha', 'timing', 'threads', 'rust_seeks']
    if args.with_cover:
        header.extend(['cover', 'max_b', 'reordered_samples'])
    out.writerow(header)
    with TemporaryDirectory(dir=args.work) as tmp:
        for codec, source, rows in cases(args):
            target = Path(tmp) / source.name
            extra = []
            if args.with_cover:
                b = 3 if codec == 'heic' else 0
                poster = cover(8)
                run(args.work / 'rust', 'transcode', codec, source, target, b, data=poster)
                for name in ('rust', 'reference'):
                    r = run(args.work / name, 'cover', codec, target, 8)
                    require(r.stdout == poster, f'{name} primary pixels')
                tables = list(timings(target, bool(rows[0].get('alpha_sha256')), len(rows)))
                for dt, offsets in tables:
                    require(dt == tuple(int(r['duration']) for r in rows), 'public stts')
                    require(bool(offsets) == bool(b), 'public ctts')
                extra = ['exact', b, sum(v != 0 for v in tables[0][1])]
            else:
                run(args.work / 'rust', 'transcode', codec, source, target)
            out.writerow(compare(args.work, codec, target, rows) + extra)
            print(source.name, len(rows), 'frames exact with both readers', flush=True)
    data = report.getvalue().encode()
    if args.check:
        require(data == baseline.read_bytes(), 'unexpected public re-encode report')
    (args.work / baseline.name).write_bytes(data)


if __name__ == '__main__':
    main()
