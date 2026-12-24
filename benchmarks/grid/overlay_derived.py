#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read Rust overlays with hidden Grid and identity inputs in libheif 1.23.7."""
import argparse
from itertools import product
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from check import run
from native import SAMPLING, save
from overlay import PROFILES, RUST, verify

VARIANTS = ('grid', 'iden', 'grid-iden', 'iden-grid', 'grid-alpha', 'nested')


def compare(folder, codec, chroma, bits, variant):
    nested = variant == 'nested'
    alpha = variant == 'grid-alpha'
    graph = [1, 149, 103, 3 if nested else 2, 3 if nested else 2, 0, 0,
             3 if alpha else 2, int(alpha), 0]
    offsets = [-9, 15, 73, -3]
    if nested:
        graph += [4, 0, 0]
        offsets += [17, 64]
    verify(folder, codec, bits, graph, (149, 103), (0x12ff, 0x8071, 0xf83a, 0x8000), offsets)
    return dict(codec=codec, writer='rust', variant=variant, sampling=SAMPLING[chroma], bits=bits,
                alpha=alpha, canvases=1 + int(nested), placements=5 if nested else 2,
                descriptor_equal=True, layer_ids_equal=True, packets_preserved=True,
                rgb8_equal=True, wide_equal=True if bits > 8 else '', threads_1_4_equal=True)


def suite():
    for codec, (chroma, bits) in product(('heic', 'avif'), PROFILES):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            run(root, [RUST, 'write-derived', codec, str(chroma), str(bits)])
            for variant in VARIANTS:
                folder = root/variant
                folder.mkdir()
                (root/f'{variant}.heif').rename(folder/'overlay.heif')
                try:
                    yield compare(folder, codec, chroma, bits, variant)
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
    print(f"{len(rows)} derived-input overlays, {sum(r['placements'] for r in rows)} placements, "
          f"{sum(r['bits'] > 8 for r in rows)} wide RGB")


if __name__ == '__main__':
    main()
