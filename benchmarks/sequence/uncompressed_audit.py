#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Inventory the pinned Catch2 targets, in-memory reader calls and RGB references."""

import argparse
from hashlib import sha256
from pathlib import Path
from xml.etree import ElementTree

from interop import ROOT, require
from profiles import save

# Keep repeated reader calls: some sections request tiles in a different order.
CALLS = {
    'alpha_composite_depth_mismatch': 1,
    'block_pixel_overpacked': 1,
    'grid_tile_mismatch': 220,
    'grid_wide_alpha': 21,
    'idat_tiled': 1,
    'mixed_chroma_depth_colorconv': 1,
    'mixed_chroma_depth_encode': 1,
    'mixed_chroma_depth_overflow': 1,
    'mixed_interleave_bit_depth': 36,
    'tile_data_fetch': 6,
    'tile_range_overflow': 2,
    'wide_component_colorconv': 1,
}


def audit(work):
    fixtures = work / 'fixtures'
    results = work / 'results'
    targets = sorted([*results.glob('uncompressed_*.xml'), results / 'component_descriptions.xml',
                      results / 'pixel_data_types.xml'])
    require(len(targets) == 34, 'incomplete target set')
    rows = []
    for path in targets:
        name = path.stem
        suite = ElementTree.parse(path).find('testsuite')
        require(suite is not None and suite.get('name') == name, name)
        require(all(suite.get(k) == '0' for k in ('skipped', 'failures', 'errors')), name)
        cases = suite.findall('testcase')
        require(cases and all(t.get('status') == 'run' for t in cases), name)
        short = name.removeprefix('uncompressed_')
        count = CALLS.get(short, 0)
        paths = sorted((fixtures / short).glob('*.heif'))
        require([p.name for p in paths] == [f'{i:03}.heif' for i in range(count)], name)
        inputs = [sha256(p.read_bytes()).digest() for p in paths]
        pixels = []
        if short == 'bayer_depth_conversion':
            pixels = [fixtures / f'bayer_{a}bit.rgb{b}' for a, b in [(8, 8), (8, 10), (12, 8), (12, 12)]]
        elif short == 'alpha_composite_depth_mismatch':
            pixels = [fixtures / short / '000.rgb8']
        refs = [sha256(p.read_bytes()).digest() for p in pixels]
        rows.append((
            name, len(cases), int(suite.get('tests')), 'passed', count, len(set(inputs)),
            sha256(b''.join(inputs)).hexdigest() if inputs else '',
            len(refs), sha256(b''.join(refs)).hexdigest() if refs else '',
        ))
    require(sum(r[1] for r in rows) == 193 and sum(r[4] for r in rows) == 292, 'pinned coverage')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/uncompressed')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = audit(args.work)
    save(
        args.work, 'uncompressed-suites',
        'suite catch_records assertions libheif_1_23_7 reader_calls unique_inputs inputs_sha256 rgb_outputs rgb_sha256',
        rows, args.check,
    )
    print(f'{len(rows)} targets, {sum(r[2] for r in rows)} assertions, {sum(r[5] for r in rows)} distinct inputs by suite')


if __name__ == '__main__':
    main()
