#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare transformed Grid HDR output to libheif components and the scalar C++ compositor."""
import argparse
from itertools import product
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from check import ROOT, WORK, require, run
from native import save


def verify(folder, codec, transfer, channels, odd, alpha):
    tag = f'{transfer}-{channels}-{odd}-{alpha}'
    src = folder/f'{tag}.heif'
    worker = WORK/'bin'/('decode-heic' if codec == 'heic' else 'decode-original')
    mode = 'display-verify-alpha' if alpha else 'display-hdr'
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (
        str(ROOT/'target/libheif-bench/install/lib'), env.get('LD_LIBRARY_PATH'))))
    mw, mh = (72, 64) if channels == 1 else (63, 56)
    depth = 8 if transfer == 'sdr' else 10
    pixels = 144*128
    first = None
    for threads in (1, 4):
        with src.open('rb') as f:
            result = subprocess.run([worker, str(threads), mode], stdin=f, env=env,
                                    capture_output=True, timeout=60)
        require(result.returncode == 0, result.stderr.decode(errors='replace'))
        expected = result.stdout
        if alpha:
            # The transparent oracle also emits the gain and RGB8 or Y10 base.
            info = list(map(float, result.stderr.split()))
            require(info[:5] == [144, 128, mw, mh, channels], 'display and gain geometry')
            require(info[-3:] == [depth, 12, 0], 'alpha precision or association')
            offset = mw*mh*channels + pixels*(3 if depth == 8 else 2)
            expected = expected[offset:]
            coverage = memoryview(expected).cast('H')[3::4]
            require(all(a == (((i*73+303) & 4095)*65535+2047)//4095
                        for i, a in enumerate(coverage)), 'coverage in display coordinates')
        require(len(expected) == pixels*(8 if alpha else 6), 'linear output size')
        require(first is None or first == expected, 'thread-dependent reference')
        first = expected
        actual = (folder/f'{tag}-{threads}.rust').read_bytes()
        require(expected == actual, f'{codec} {tag} at {threads} threads')
        yield dict(codec=codec, transfer=transfer, bits=depth, tiles=4, gain_channels=channels,
                   gain_width=mw, gain_height=mh, crop_left=10+odd, crop_top=22+odd,
                   width=144, height=128, alpha_bits=12 if alpha else '', threads=threads,
                   output='RGBA16' if alpha else 'RGB16', pixels=pixels, equal=True)


def suite():
    for codec in ('heic', 'avif'):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            run(folder, [WORK/'debug/grid-hdr', codec])
            for case in product(('sdr', 'pq', 'hlg'), (1, 3), (0, 1), (0, 1)):
                yield from verify(folder, codec, *case)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian reference required')
    rows = list(suite())
    require(len(rows) == 96, 'incomplete transformed HDR cases')
    save(args.output, rows)
    print('48 transformed ISO files, 96 RGB16/RGBA16 comparisons matched')


if __name__ == '__main__':
    main()
