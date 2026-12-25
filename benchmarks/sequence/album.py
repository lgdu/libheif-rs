#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent depth syntax, still collections, animation and raw metadata."""
import argparse
import csv
import hashlib
import io
import math
from itertools import product
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from interop import ROOT, require, run

BASELINE = ROOT/'docs/sequence-depth.csv'
DEPTH = b'urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0'
HEVC = b'urn:mpeg:hevc:2015:auxid:2\0'
KINDS = ('inverse-z', 'disparity', 'linear-z', 'nonlinear')


def properties(k, urn):
    # Hand-built fields for near=1/2, far=16 or view 7, disparity [-2,30].
    # Do not use either reader to derive the other writer's reference data.
    bits = ('0011' if k % 2 else '1100') + ('1', '010', '011', '00100')[k]
    if k % 2:
        bits += '0001000' + '10100000' + '000000' + '00100011' + '00010' + '111'
    else:
        bits += '00011110' + '000000' + '00100011' + '000000'
    if k == 3:
        bits += '011' + '010' + '00100' + '0001000'
    if len(bits) % 8:
        bits += '1'
        bits += '0' * (-len(bits) % 8)
    n = len(bits)//8
    nal = b'\x4e\x01\xb1' + bytes([n]) + int(bits, 2).to_bytes(n, 'big') + b'\x80'
    aux = bytes(4) + urn + struct.pack('>II', len(nal)+4, len(nal)) + nal
    shift = 30 if k >= 2 else 31
    camera = struct.pack('>Iiii', shift << 8 | (0x1f0001 if k >= 2 else 0),
                         3 << (shift-2), 1 << (shift-1), 3 << (shift-3))
    if k >= 2:
        camera += struct.pack('>ii', 5 << 28, -(1 << 28))
    return aux, camera


def calibration(k):
    aux, cam = properties(k, DEPTH)
    return (struct.pack('>I4s', len(aux)+8, b'auxC') + aux +
            struct.pack('>I4s', len(cam)+8, b'cmin') + cam)


def plane(seed, count, bits):
    fmt = 'B' if bits == 8 else 'H'
    return struct.pack(f'<{count}{fmt}', *((i*5 + (i//64)*3 + seed*47) % (1 << bits)
                                            for i in range(count)))


def linearize(code, bits):
    # ITU-T H.265 G-10, literal segment computation for deviations 1, 3, 7.
    last = (1 << bits) - 1
    knots = [(p - d, p + d) for i, d in enumerate((0, 1, 3, 7, 0))
             for p in [last * i // 4]]
    for (x1, y1), (x2, y2) in zip(knots, knots[1:]):
        if x1 <= code <= x2:
            return min(last, math.floor((code - x1) * (y2 - y1) / (x2 - x1) + y1 + 0.5))
    raise ValueError("missing disparity segment")


def distances(bits, kind, seed):
    # Independent reconstruction from the known source, including the ray
    # through the principal point. Synthetic baseline and infinity disparity.
    limit = (1 << bits)-1
    result = []
    for x, y in ((0, 0), (32, 24), (63, 63), (41, 6)):
        code = ((y*64+x)*5 + y*3 + seed*47) & limit
        if kind == 3:
            code = linearize(code, bits)
        z = (16*limit/(limit+31*code), 3*limit/(limit+16*code),
             (limit+31*code)/(2*limit), 3*limit/(limit+16*code))[kind]
        v = (y-24)/(80 if kind >= 2 else 48)
        u = (x-32+v*(0.125 if kind >= 2 else 0))/48
        result.extend([z, math.sqrt(z*z + (v*z)**2 + (u*z)**2)])
    return result


def timed_sample(kind, i):
    n = 30 if i % 2 else 14
    pose = struct.pack('>Iii3' + ('i' if n == 30 else 'h') + 'I',
                       45 + 16 * (i % 2), i-3, 42, 0, 0, i << (n - 3), 99)
    return calibration((kind+2+i) % 4) + struct.pack('>I4s', len(pose)+8, b'cmex') + pose


def check(work, root, codec, writer, bits, primary, kind, timed=False):
    path = root/f'album.{codec}'
    depth = writer == 'rust'
    args = (codec, path, bits, primary, kind, 2 if timed else int(depth))
    raw = b''.join(plane(i, count, bits) for i, count in enumerate((6144, 12288, 6144, 4096, 4096)))
    props = b''
    if not depth:
        for k in (kind, (kind+1) % 4):
            for data in properties(k, DEPTH if codec == 'avif' else HEVC):
                props += struct.pack('<I', len(data)) + data
    movie = bytearray()
    for i, ticks in enumerate((40, 20, 30)*2):
        movie += struct.pack('<I', ticks) + plane(i+10, 6144, bits)
        if depth:
            movie += plane(i+30, 4096, bits)
    run(work/writer, 'album-write', *args, 1, data=raw + props + movie)
    expected = raw + movie
    if timed:
        expected += b''.join(timed_sample(kind, i) for i in range(6))
    elif depth:
        expected += calibration((kind+2) % 4)
    values = distances(bits, kind, 3) + distances(bits, (kind+1) % 4, 4)
    if depth:
        for i in range(6):
            values.extend(distances(bits, (kind+2+(i if timed else 0)) % 4, i+30))
    for reader, threads in product(('rust', 'reference'), (1, 4)):
        result = run(work/reader, 'album-read', *args, threads).stdout
        if reader == 'rust':
            measured = struct.unpack(f'<{len(values)}d', result[len(expected):])
            require(all(math.isclose(a, b, rel_tol=1e-12) for a, b in zip(measured, values)),
                    'axial Z or camera distance')
            result = result[:len(expected)]
        if result != expected:
            offset = next((i for i, (a, b) in enumerate(zip(result, expected)) if a != b),
                          min(len(expected), len(result)))
            raise ValueError(f'{args} {reader} at {offset}/{len(expected)}: '
                             f'{result[offset:offset+12].hex()} vs {expected[offset:offset+12].hex()}')
    nonlinear = 3 in (kind, (kind+1) % 4)
    return [codec, writer, bits, primary, KINDS[kind], KINDS[(kind+1) % 4],
            KINDS[(kind+2) % 4] if depth else '', 3, 2, 6, 6 if depth else 0, 24,
            'exact', 'exact', 'exact', 'exact', 'exact',
            'omitted' if nonlinear else '', 'exact' if depth else '', len(values)//2]


def public_depth(work, heic, avif, check_baseline):
    # Both public fixtures have depth samples without a distance scale.
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow('codec name width height bits planes y_samples raw_match calibration sha256'.split())
    for codec, path, w, h, count in [
            ('heic', heic/'heic.fyi/depth-map.heic', 1200, 900, 1),
            ('avif', avif/'libavif/tests/data/colors-animated-8bpc-depth-exif-xmp.avif', 150, 150, 5)]:
        a, b = [run(work/side, 'public-depth', codec, path, 8).stdout for side in ('rust', 'reference')]
        require(a == b, 'public depth samples changed')
        r = io.BytesIO(a)
        sha = hashlib.sha256()
        for _ in range(count):
            require(list(map(int, r.readline().split())) == [w, h, 8], 'depth format')
            plane_y = r.read(w*h)
            require(len(plane_y) == w*h, 'short depth data')
            sha.update(plane_y)
        require(not r.read(), 'extra depth data')
        table.writerow([codec, path.name, w, h, 8, count, count*w*h, 'exact', 'absent', sha.hexdigest()])
    name = 'sequence-depth-public.csv'
    data = buf.getvalue().encode()
    if check_baseline:
        require(data == (ROOT/'docs'/name).read_bytes(), 'public depth comparison changed')
    (work/name).write_bytes(data)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    ap.add_argument('--heic-data', type=Path)
    ap.add_argument('--avif-data', type=Path)
    ap.add_argument('--public-only', action='store_true')
    args = ap.parse_args()
    if args.public_only or args.heic_data or args.avif_data:
        if not args.heic_data or not args.avif_data:
            ap.error('both public data directories are required')
        public_depth(args.work, args.heic_data, args.avif_data, args.check)
        if args.public_only:
            return
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow(('codec writer bits primary item_4 item_5 depth_track visible depth_items frames '
                    'depth_frames rust_seeks native_planes timing intrinsics representation_fields '
                    'rust_full_model libheif_nonlinear_model libheif_raw_calibration distance_points').split())
    with TemporaryDirectory(dir=args.work) as folder:
        for case in product(('heic', 'avif'), ('rust', 'reference'), (8, 10, 12), (1, 2, 3), range(4)):
            print(*case, flush=True)
            table.writerow(check(args.work, Path(folder), *case))
    data = buf.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'depth comparison changed')
    (args.work/BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
