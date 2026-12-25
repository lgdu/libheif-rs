#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P10.24. Independently check the camera pose, pixel mapping and timed updates."""
import argparse
import csv
import io
from itertools import product
import math
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

import album
from interop import ROOT, require, run
from regions import operations, SOURCE


def raster(ops):
    # Move the original integer addresses. No projection matrix is involved.
    pixels = [[(x, y) for x in range(64)] for y in range(64)]
    for op in ops:
        if op == 'crop':
            pixels = [row[6:54] for row in pixels[8:50]]
        elif op == 'vertical':
            pixels.reverse()
        elif op == 'horizontal':
            pixels = [row[::-1] for row in pixels]
        else:
            for _ in range(int(op[3:])//90):
                pixels = list(zip(*pixels))[::-1]
    return pixels


def rotate(q, p):
    # Unit quaternion action v' = v + 2(q_w (q x v) + q x (q x v)).
    w = math.sqrt(1 - sum(x*x for x in q))

    def cross(v):
        return [q[i-2]*v[i-1] - q[i-1]*v[i-2] for i in range(3)]

    t = cross(p)
    return [a+2*(w*b+c) for a, b, c in zip(p, t, cross(t))]


def projected(pixels):
    # Recover the two signed basis vectors from adjacent pixel addresses.
    x, y = pixels[0][0]
    result = []
    for u, v in (pixels[0][1], pixels[1][0]):
        a, b = u-x, v-y
        result.extend([a*48, b*80-a/8, a*(32-x)+b*(24-y)])
    return result + [0, 0, 1]


def camera(work, folder, codec, writer, mode, precision):
    path = folder / f'camera.{codec}'
    args = (codec, path, 8, mode, precision)
    n = precision-2
    q = (0.25, -0.5, 0.125 + (2**-20 if precision == 32 else 0.))
    raw = SOURCE
    if writer == 'reference':
        cam = album.properties(3, album.DEPTH)[1]
        pose = struct.pack('>Iiii3' + ('i' if precision == 32 else 'h') + 'I',
                           63 if precision == 32 else 47, -1025, 0, 17,
                           *(int(v*(1 << n)) for v in q), 0xf0000042)
        for body in (cam, pose):
            raw += struct.pack('<I', len(body)) + body
    run(work/writer, 'camera-write', *args, data=raw)
    grid = raster(operations(mode))
    height, width = len(grid), len(grid[0])
    addresses = [p for row in grid for p in row]
    y_plane = bytes(SOURCE[y*64+x] for x, y in addresses)
    rotation = [a for row in zip(*(rotate(q, p) for p in ((1,0,0), (0,1,0), (0,0,1)))) for a in row]
    k = projected(grid)
    error = 0.
    for reader in ('rust', 'reference'):
        stream = io.BytesIO(run(work/reader, 'camera-read', *args).stdout)
        values = list(map(float, stream.readline().split()))
        require(len(values) == 20 and values[-2:] == [width, height], 'camera raster')
        require(all(abs(a-b) <= 1e-12 for a,b in zip(values[:9], rotation)), 'quaternion')
        require(stream.read(width*height) == y_plane, 'displayed pixels')
        if reader == 'rust':
            require(values[9:18] == k, 'display projection')
            for x, y in addresses:
                ox, oy, *world = struct.unpack('<BB3d', stream.read(26))
                require((ox, oy) == (x, y), 'inverse pixel')
                v = (y-24)/80
                u = (x-32+v/8)/48
                expected = rotate(q, (2*u, 2*v, 2))
                diff = max(abs(a-b-c/1024) for a,b,c in zip(world, expected, (-1025,0,17)))
                require(diff < 1e-12, 'camera to world')
                error = max(diff, error)
        else:
            intrinsic = 'exact' if values[9:18] == k else 'different'
            if mode == 0:
                require(intrinsic == 'exact', 'original intrinsics')
        require(not stream.read(), 'trailing output')
    return [codec, writer, mode, precision, '+'.join(operations(mode)) or 'none', width, height,
            'exact', 'exact', 'exact', intrinsic, width*height, f'{error:.3g}']


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    work = args.work

    def record(name, fields, rows):
        buf = io.StringIO()
        table = csv.writer(buf, lineterminator='\n')
        table.writerow(fields.split())
        table.writerows(rows)
        (work/name).write_text(buf.getvalue())
        if args.check:
            require((ROOT/'docs'/name).read_bytes() == (work/name).read_bytes(), name)

    with TemporaryDirectory(dir=work) as folder:
        rows = []
        for codec, bits, kind in product(('heic', 'avif'), (8, 10, 12), range(4)):
            print('timeline', codec, bits, kind, flush=True)
            result = album.check(work, Path(folder), codec, 'rust', bits, 1, kind, True)
            rows.append([codec, bits, kind, 90000, 6, 16200, 'exact', 'exact', 'exact',
                         'exact', result[-1]])
        record('sequence-calibration.csv', 'codec bits offset clock updates duration '
               'libheif_raw depth_pixels lookup export distance_points', rows)
        rows = []
        for codec, writer, mode in product(('heic','avif'), ('rust','reference'), range(36)):
            precision = 32 if (mode//4+mode) % 2 else 16
            print(codec, writer, mode, precision, flush=True)
            rows.append(camera(work, Path(folder), codec, writer, mode, precision))
        record('camera-projection.csv', 'codec writer mode precision transforms width height '
               'raw_pose libheif_rotation pixel_map libheif_display_matrix world_points max_abs_error', rows)


if __name__ == '__main__':
    main()
