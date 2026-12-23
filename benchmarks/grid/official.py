#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check native YUV and Alpha on the official, hash-pinned AVIF grid primaries."""
import argparse
import csv
from filecmp import cmp
from hashlib import sha256
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, ROOT, require, run
from native import RUST, SAMPLING, save


def rows(name):
    with (ROOT/'docs'/name).open(newline='') as f:
        return list(csv.DictReader(f))


def compare(folder, row, alpha):
    bits = int(row['depth'])
    rust = run(folder, [RUST, 'canvas', 'avif'])
    ref = run(folder, [ORIGINAL, 'canvas', 'avif', str(alpha), str(bits)])
    require(ref == rust, f'layout: {ref} vs {rust}')
    w, h, fmt, depth = map(int, ref[-4:])
    require((w, h, depth) == (int(row['width']), int(row['height']), bits), 'grid dimensions or bit depth')
    if alpha:
        require(int(ref[0]) == alpha and int(ref[1]) == int(row['alpha'] == 'prem'), 'alpha association')
    cw = (w+1)//2 if fmt in (1, 2) else w
    ch = (h+1)//2 if fmt == 1 else h
    color_bytes = (w*h + (2*cw*ch if fmt else 0)) * (2 if bits > 8 else 1)
    mask_bytes = w*h*(2 if alpha > 8 else 1) if alpha else 0
    original = folder/'planes.ref'
    require(original.stat().st_size == color_bytes+mask_bytes, 'plane length')
    require(cmp(original, folder/'planes.rust', shallow=False), 'YUV or Alpha differs')
    return dict(repository=row['mode'], path=row['path'], width=w, height=h, tiles=row['tiles'],
                sampling=SAMPLING[fmt], bits=bits, alpha_bits=alpha or '',
                premultiplied=bool(int(ref[1])) if alpha else '', color_bytes=color_bytes,
                alpha_bytes=mask_bytes, planes_equal=True, alpha_equal=True if alpha else '',
                threads_1_4_equal=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian libheif reference required')
    manifest = json.loads((ROOT/'benchmarks/avif-gain/official.json').read_text())
    depths = {(r['repository'], r['path']): int(r['alpha_bits'] or 0)
              for r in rows('avif-official.csv') if r['mode'] == 'primary' and r['result'] == 'same'}
    results = []
    for row in rows('grid-official.csv'):
        repo, path = row['mode'], row['path']
        src = args.data/repo/path
        require(sha256(src.read_bytes()).hexdigest() == manifest[repo]['samples'][path], 'input hash')
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/'grid.heif').symlink_to(src.resolve())
            results.append(compare(folder, row, depths[repo, path]))
    require(len(results) == 11 and sum(bool(r['alpha_bits']) for r in results) == 5, 'incomplete comparisons')
    save(args.output, results)
    print(sum(r['color_bytes'] for r in results), 'YUV bytes and',
          sum(r['alpha_bytes'] for r in results), 'Alpha bytes matched')


if __name__ == '__main__':
    main()
