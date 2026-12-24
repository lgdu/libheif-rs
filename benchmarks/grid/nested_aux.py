#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Test nested image graphs with alpha and/or ISO 21496-1 textures."""
import argparse
from itertools import product
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, ROOT, WORK, require, run
from native import SAMPLING, compare_files, save

RUST = WORK/'debug/grid-nested-aux'
BASE = WORK/'debug/image-orientation'
W, H = 144, 128
N = W*H


def reference(file, codec, mode, threads):
    worker = WORK/'bin'/('decode-heic' if codec == 'heic' else 'decode-original')
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (
        str(ROOT/'target/libheif-bench/install/lib'), env.get('LD_LIBRARY_PATH'))))
    with file.open('rb') as src:
        result = subprocess.run([worker, str(threads), mode], stdin=src, env=env,
                                capture_output=True, timeout=60)
    require(result.returncode == 0, result.stderr.decode(errors='replace'))
    return result.stdout, list(map(float, result.stderr.split()))


def texture(channels):
    if channels == 1:
        return 72, 64, bytes((i*17) & 255 for i in range(72*64))
    return 63, 56, bytes((i*13+42) & 255 for i in range(63*56*3))


def compare(folder, codec, shape, transfer, mode, channels):
    tag = f'{shape}-{transfer}-{mode}-{channels}'
    file = folder/'image.heif'
    (folder/(tag+'.heif')).replace(file)
    mask = mode != 'opaque'
    prem = mode == 'prem'
    bits = 8 if transfer == 'sdr' else 10
    sampling = 3 if bits == 8 else 1
    layout = [str(W), str(H), str(sampling), str(bits)]
    props = ['172', '166', '3', 'r90', 'c10,22,144,128', 'm1']
    coverage = []
    if mask:
        props.extend([str(W), str(H), '0'])
        layout = ['12', str(int(prem)), *layout]
        coverage = [(i*73+303) & 4095 for i in range(N)]
        if prem:
            coverage = [3584 + (a & 511) for a in coverage]
    ref = run(folder, [ORIGINAL, 'orientation', codec, '12' if mask else '0', str(bits)])
    rust = run(folder, [BASE, 'nested', codec])
    require([s.decode() for s in ref] == props+layout, 'original properties or plane layout')
    require([s.decode() for s in rust] == layout, 'Rust native plane layout')
    compare_files(folder, 0, 0, bits if not mask else 8, True)
    if mask:
        decoded = memoryview((folder/'planes.ref').read_bytes()[-2*N:]).cast('H')
        require(list(decoded) == coverage, 'source Alpha not in display coordinates')
    mw = mh = output = ''
    if channels:
        run(folder, [RUST, 'verify', codec, mode, str(channels)])
        output = 'RGBA16' if mask else 'RGB16'
        mw, mh, gain = texture(channels)
        previous = None
        for threads in (1, 4):
            # The transparent verifier emits the native gain, the RGB8 or
            # PQ/HLG Y10 base, then its independent scalar HDR composite.
            if mask:
                data, desc = reference(file, codec, 'display-verify-alpha', threads)
                require(desc[:5] == [W, H, mw, mh, channels], 'gain and display dimensions')
                require(desc[-3:] == [bits, 12, int(prem)], 'depth or association')
                expected = data[:len(gain)]
                hdr = data[len(gain)+N*(3 if bits == 8 else 2):]
                alpha = memoryview(hdr).cast('H')[3::4]
                require(list(alpha) == [(a*65535+2047)//4095 for a in coverage], 'RGBA16 coverage')
            else:
                expected, desc = reference(file, codec, 'map', threads)
                require(desc[:2] == [mw, mh], 'gain dimensions')
                hdr, _ = reference(file, codec, 'display-hdr', threads)
            require(expected == gain == (folder/f'map-{threads}.rust').read_bytes(), 'gain samples')
            require(len(hdr) == N*(8 if mask else 6), 'linear output size')
            require(previous is None or previous == hdr, 'thread-dependent reference')
            require(hdr == (folder/f'hdr-{threads}.rust').read_bytes(), f'HDR at {threads} threads')
            previous = hdr
    return dict(codec=codec, shape=shape, transfer=transfer, bits=bits, sampling=SAMPLING[sampling],
                width=W, height=H, alpha=mode, alpha_bits=12 if mask else '',
                gain_channels=channels or '', gain_width=mw, gain_height=mh, output=output,
                planes_equal=True, packed_equal=True, source_alpha_equal=True if mask else '',
                gain_equal=True if channels else '', hdr_equal=True if channels else '',
                threads_1_4_equal=True)


def suite():
    for codec in ('heic', 'avif'):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            run(folder, [RUST, 'write', codec])
            for case in product(('iden-grid', 'grid-grid'), ('sdr', 'pq', 'hlg'),
                                ('opaque', 'straight', 'prem'), (0, 1, 3)):
                if case[2:] == ('opaque', 0):
                    continue
                try:
                    yield compare(folder, codec, *case)
                except Exception as exc:
                    raise ValueError((codec, *case)) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian libheif reference required')
    rows = list(suite())
    require(len(rows) == 96 and sum(bool(r['hdr_equal']) for r in rows) == 72, 'nested coverage')
    save(args.output, rows)
    print('96 nested graphs, 72 Alpha, 72 ISO gain maps, 144 HDR comparisons matched')


if __name__ == '__main__':
    main()
