#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read HEIF region annotations and verify geometry against a pixel map."""
import argparse
import csv
import io
import struct
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

from interop import ROOT, require, run

BASELINE = ROOT / 'docs/regions.csv'
SOURCE = bytes((i*31 + (i//64)*7) % 256 for i in range(6144))


def operations(mode):
    ops = []
    if mode >= 12:
        ops.append('crop')
    if mode % 4:
        ops.append(f'ccw{mode % 4 * 90}')
    if mode//4 % 3:
        ops.append(('vertical', 'horizontal')[mode//4 % 3 - 1])
    return ops[::-1] if mode >= 24 else ops


def expected(ops, bits, legacy, coded):
    # Rearrange sample rows directly, independently of the affine transform.
    raster = [SOURCE[i:i+64] for i in range(0, 4096, 64)]
    for op in ops:
        if op == 'crop':
            raster = [r[6:54] for r in raster[8:50]]
        elif op == 'vertical':
            raster.reverse()
        elif op == 'horizontal':
            raster = [r[::-1] for r in raster]
        else:
            for _ in range(int(op[3:])//90):
                raster = list(map(bytes, zip(*raster)))[::-1]

    def xy(x, y, wide=False):
        w = h = 64
        if legacy and any(op in ('ccw90', 'ccw270') for op in ops):
            y = x  # upstream 1.23.7 substitutes x for y in the first row
        if not wide:
            x, y = x*2, y*4
        for op in ops:
            if op == 'crop':
                x, y, w, h = x-6, y-8, 48, 42
            elif op == 'vertical':
                y = h-1-y
            elif op == 'horizontal':
                x = w-1-x
            else:
                for _ in range(int(op[3:])//90):
                    x, y, w, h = y, w-1-x, h, w
        return x, y

    data = io.BytesIO()

    def line(*values):
        data.write((' '.join(map(str, values))+'\n').encode())

    def pt(x, y):
        return x, y, *xy(x, y)

    def extent(w, h):
        # The upstream extent getter is independent of its point bug.
        dx, dy = w*2, h*4
        for op in ops:
            if op == 'vertical':
                dy = -dy
            elif op == 'horizontal':
                dx = -dx
            elif op.startswith('ccw'):
                for _ in range(int(op[3:])//90):
                    dx, dy = dy, -dx
        return dx, dy

    def inline(x, y, w, h, packed):
        line(5, x, y, w, h, len(packed))
        data.write(packed)
        line(w, h, 8)
        data.write(bytes(255 if packed[i//8] & (128 >> (i % 8)) else 0 for i in range(w*h)))

    line(len(raster[0]), len(raster))
    data.write(b''.join(raster))
    line(3, 32, 16, 8)
    line(0, *pt(7, 5))
    line(1, -2, 3, 10, 7, *xy(-2, 3), *extent(10, 7))
    line(2, 5, 9, 4, 2, *xy(5, 9), *extent(4, 2))
    line(3, 3, *pt(3, 6), *pt(10, 1), *pt(-4, 9))
    inline(2, 1, 5, 3, b'\x83\x62')
    mask = bytes((i*37+11) % 256 for i in range(39*bits//8))
    w, h = (64, 64) if coded else (13, 3)
    line(4, -1, 4, w, h, 2)
    line(w, h, bits)
    data.write(coded[:4096*(1 if bits == 8 else 2)] or mask)
    binary = ''.join(str(mask[y*13+x] >> 7) for y in range(3) for x in range(11))
    inline(6, 2, 11, 4, int(binary.ljust(48, '0'), 2).to_bytes(6, 'big'))
    line(6, 2, *pt(2, 7), *pt(8, 6))
    line(4, 64, 64, 1)
    line(0, -40000, 70000, *xy(-40000, 70000, True))
    return data.getvalue(), xy(7, 5), len(raster[0])*len(raster)


def compare(work, path, codec, writer, bits, mode, kind="mski"):
    args = codec, path, bits, mode
    ops = operations(mode)
    coded = b''
    if kind != 'mski':
        n = 4096 if kind == 'mono' else 6144
        fmt = 'B' if bits == 8 else 'H'
        coded = struct.pack(f'<{n}{fmt}', *((i*19+33) % (1 << bits) for i in range(n)))
    run(work/writer, 'regions-write', *args, kind, data=SOURCE+coded)
    result = {}
    mask_api = 'direct'
    for reader, policy in [('reference', 'legacy'), ('rust', 'legacy'), ('rust', 'pixel')]:
        proc = run(work/reader, 'regions-read', *args, policy)
        if b'NATIVE_Y_AFTER_3003' in proc.stderr:
            require(reader == 'reference' and kind == '420', 'unexpected fallback')
            mask_api = 'native-y-after-3003'
        got = proc.stdout
        want, point, pixels = expected(ops, bits, policy == 'legacy', coded)
        if got != want:
            i = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), min(len(got), len(want)))
            raise ValueError(f'{args} {writer} {reader} {policy} at {i}: '
                             f'{got[i:i+32]!r} vs {want[i:i+32]!r}')
        result[policy] = point
    diff = result['pixel'] != result['legacy']
    require(diff == (mode % 2 == 1), 'quarter-turn difference')
    return [codec, writer, kind, bits, mode, '+'.join(ops) or 'identity', 2, 9, 3, pixels,
            'exact', 'exact', 'exact', 'exact', mask_api, *result['pixel'], *result['legacy'],
            'quarter-turn' if diff else 'same']


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow(('codec writer mask_kind mask_bits mode operations items regions masks luma_samples '
                    'raw_geometry mask_samples pixel_map libheif_mode mask_api pixel_x pixel_y '
                    'libheif_x libheif_y default_vs_libheif').split())
    with TemporaryDirectory(dir=args.work) as folder:
        for codec, kind, bits in product(('heic', 'avif'), ('mono', '420'), (8, 10, 12)):
            table.writerow(compare(args.work, Path(folder)/f'test.{codec}', codec, 'rust', bits, 0, kind))
        print('12 coded masks OK', flush=True)
        for codec, (writer, bits) in product(('heic', 'avif'), [('rust', 8), ('reference', 8), ('rust', 16)]):
            for mode in range(36):
                table.writerow(compare(args.work, Path(folder)/f'test.{codec}', codec, writer, bits, mode))
            print(codec, writer, bits, '36 cases OK', flush=True)
    data = buf.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'region comparison changed')
    (args.work / BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
