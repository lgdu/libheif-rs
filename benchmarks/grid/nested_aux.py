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


def texture(channels, nested=False):
    if nested:
        width, height = (72, 64) if channels == 1 else (63, 56)
        # Undo the root mirror, crop, quarter-turn and inner top/bottom flip.
        pixels = ((93-width+x)*96 + 90-y for y, x in product(range(height), range(width)))
        if channels == 1:
            return width, height, bytes(i*17 & 255 for i in pixels)
        return width, height, bytes(((3*i+c)*13+42) & 255 for i in pixels for c in range(3))

    if channels == 1:
        return 72, 64, bytes((i*17) & 255 for i in range(72*64))
    return 63, 56, bytes((i*13+42) & 255 for i in range(63*56*3))


def compare(folder, codec, shape, transfer, mode, channels, graphs=''):
    tag = (graphs+'-' if graphs else '') + f'{shape}-{transfer}-{mode}-{channels}'
    deep_mask = graphs in ('alpha', 'both')
    deep_gain = graphs in ('gain', 'both')
    file = folder/'image.heif'
    (folder/(tag+'.heif')).replace(file)
    mask = mode != 'opaque'
    prem = mode == 'prem'
    bits = 8 if transfer == 'sdr' else 10
    sampling = 3 if bits == 8 else 1
    layout = [str(W), str(H), str(sampling), str(bits)]
    props = ['172', '166', '3', 'r90', 'c10,22,144,128', 'm1']
    if shape == 'coded':
        props = [str(W), str(H), '0']
    coverage = []
    if mask:
        props.extend(['160', '144', '3', 'r90', 'c0,8,144,128', 'm1'] if deep_mask
                     else [str(W), str(H), '0'])
        layout = ['12', str(int(prem)), *layout]
        # A single 96×144 coded mask is used at both positions of a
        # clipped 160×144 grid. Invert the two levels independently.
        pixels = (x*96 + (151-y) % 96 for y, x in product(range(H), range(W))) if deep_mask else range(N)
        coverage = [(i*73+303) & 4095 for i in pixels]
        if prem:
            coverage = [3584 + (a & 511) for a in coverage]
    rust = run(folder, [BASE, 'nested', codec])
    require([s.decode() for s in rust] == layout, 'Rust native plane layout')
    for worker_mode in (('orientation', 'orientation4') if graphs else ('orientation',)):
        ref = run(folder, [ORIGINAL, worker_mode, codec, '12' if mask else '0', str(bits)])
        require([s.decode() for s in ref] == props+layout, f'original properties or plane layout: {ref!r}')
        compare_files(folder, 0, 0, bits if not mask else 8, True)
    if mask:
        decoded = memoryview((folder/'planes.ref').read_bytes()[-2*N:]).cast('H')
        require(list(decoded) == coverage, 'source Alpha not in display coordinates')
    mw = mh = output = ''
    if channels:
        run(folder, [RUST, 'verify', codec, mode, str(channels)])
        output = 'RGBA16' if mask else 'RGB16'
        mw, mh, gain = texture(channels, deep_gain)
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
                prefix = 'grid-' if graphs else ''
                expected, desc = reference(file, codec, prefix+'map', threads)
                require(desc[:2] == [mw, mh], 'gain dimensions')
                hdr, _ = reference(file, codec, prefix+'display-hdr', threads)
            require(expected == gain == (folder/f'map-{threads}.rust').read_bytes(), 'gain samples')
            require(len(hdr) == N*(8 if mask else 6), 'linear output size')
            require(previous is None or previous == hdr, 'thread-dependent reference')
            require(hdr == (folder/f'hdr-{threads}.rust').read_bytes(), f'HDR at {threads} threads')
            previous = hdr
    row = dict(codec=codec, shape=shape, transfer=transfer, bits=bits, sampling=SAMPLING[sampling],
                width=W, height=H, alpha=mode, alpha_bits=12 if mask else '',
                gain_channels=channels or '', gain_width=mw, gain_height=mh, output=output,
                planes_equal=True, packed_equal=True, source_alpha_equal=True if mask else '',
                gain_equal=True if channels else '', hdr_equal=True if channels else '',
                threads_1_4_equal=True)
    if graphs:
        row.update(nested_auxiliaries=graphs, alpha_graph='iden-grid' if deep_mask else '',
                   gain_graph='grid-iden' if deep_gain else '')
    return row


def suite(graphs=False):
    for codec in ('heic', 'avif'):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            run(folder, [RUST, 'write-graphs' if graphs else 'write', codec])
            shapes = ('coded', 'grid-grid') if graphs else ('iden-grid', 'grid-grid')
            groups = ('alpha', 'gain', 'both') if graphs else ('',)
            for case in product(shapes, ('sdr', 'pq', 'hlg'), ('opaque', 'straight', 'prem'),
                                (0, 1, 3), groups):
                mode, channels, group = case[2:]
                if mode == 'opaque' and (not channels or group in ('alpha', 'both')):
                    continue
                if not channels and group in ('gain', 'both'):
                    continue
                try:
                    yield compare(folder, codec, *case)
                except Exception as exc:
                    raise ValueError((codec, *case)) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--graphs-output', type=Path, help='Check independent nested alpha and gain graphs')
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian libheif reference required')
    if not (args.output or args.graphs_output):
        parser.error('specify --output or --graphs-output')
    if args.output:
        rows = list(suite())
        require(len(rows) == 96 and sum(bool(r['hdr_equal']) for r in rows) == 72, 'nested coverage')
        save(args.output, rows)
        print('96 nested graphs, 72 Alpha, 72 ISO gain maps, 144 HDR comparisons matched')
    if args.graphs_output:
        rows = list(suite(True))
        require(len(rows) == 192 and sum(bool(r['hdr_equal']) for r in rows) == 168,
                'independent graph coverage')
        save(args.graphs_output, rows)
        print('192 auxiliary graphs, 168 Alpha, 168 ISO gain maps, 336 HDR comparisons matched')


if __name__ == '__main__':
    main()
