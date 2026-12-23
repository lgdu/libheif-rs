#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify nested HEIC and AVIF item graphs, individual frames and tiles against libheif."""
import argparse
from itertools import product
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, WORK, require, run
from native import SAMPLING, compare_files, save, source

RUST = WORK/'debug/grid-derived'
PROFILES = [(0, 8), (1, 8), (1, 10), (2, 12), (3, 10), (3, 12)]
# Expected display dimensions from the requested transforms, independent of either reader.
SIZES = {
    'iden': (80, 80),
    'iden-chain': (65, 67),
    'iden-grid': (70, 134),
    'grid-mixed': (148, 76),
    'grid-repeated': (128, 136),
    'grid-grid': (206, 138),
    'grid-iden-grid': (136, 126),
}


def compare(folder, codec, chroma, bits, variant):
    graph = (folder/'graph').read_text().splitlines()
    rust = run(folder, [RUST, 'read', codec])
    ref = run(folder, [ORIGINAL, 'derived', codec, '0', str(bits)])
    require(rust == ref, f'layout, depth or tile IDs: {rust} vs {ref}')
    width, height, sampling = map(int, ref[:3])
    require((width, height) == SIZES[variant], 'display size')
    tiles = 0
    for item in range(1, len(graph)+1):
        depth, cols, rows = map(int, ref[3:6])
        require(depth == bits and cols*rows > 0, f'item {item} depth or tile count')
        n = 12 + cols*rows*9
        require(len(ref) >= n, f'item {item} plane descriptors')
        compare_files(folder, cols, rows, depth, item == 1, '' if item == 1 else f'{item}-')
        tiles += cols*rows
        ref = ref[n:]
    require(not ref, 'extra plane descriptors')
    return dict(codec=codec, variant=variant, source=SAMPLING[chroma], bits=bits,
                output=SAMPLING[sampling], width=width, height=height, items=len(graph),
                tiles=tiles, graph_equal=True, layout_and_ids_equal=True, planes_equal=True,
                full_tiles_equal=True, clipped_tiles_equal=True, parallel_equal=True,
                rgb8_equal=True, wide_equal=True if bits > 8 else '')


def suite():
    for codec, (chroma, bits) in product(('heic', 'avif'), PROFILES):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/'source').write_bytes(source(chroma, bits, 13, 160, 80))
            run(folder, [RUST, 'write', codec, str(chroma), str(bits), '13', '160', '80'])
            for variant in SIZES:
                case = folder/variant
                case.mkdir()
                (folder/f'{variant}.heif').rename(case/'grid.heif')
                (folder/f'{variant}.graph').rename(case/'graph')
                try:
                    yield compare(case, codec, chroma, bits, variant)
                except Exception as exc:
                    raise ValueError((codec, SAMPLING[chroma], bits, variant)) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if sys.byteorder != 'little':
        parser.error('little-endian libheif reference required')
    rows = list(suite())
    save(args.output, rows)
    print(f"{len(rows)} graphs, {sum(r['items'] for r in rows)} items, "
          f"{sum(r['tiles'] for r in rows)} full and visible tiles matched libheif")


if __name__ == '__main__':
    main()
