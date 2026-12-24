#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read HEIC and AVIF overlays with the public libheif 1.23.7 API."""
import argparse
from itertools import product
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, WORK, require, run
from native import SAMPLING, save

RUST = WORK/'debug/grid-overlay'
PROFILES = [(0, 8), (1, 8), (1, 10), (2, 12), (3, 10), (3, 12)]
OVERLAP = [(2, -7, 8), (3, 29, -12)]
LAYERS = {
    'clip': [(2, -57, -35), (3, 28, 17)],
    'overlap': OVERLAP,
    'reverse': OVERLAP[::-1],
    'outside': [(2, -96, 0), (3, 141, 0), (3, 0, -64), (2, 0, 103)],
    'long': [(3, -(2**31), 0), *OVERLAP, (2, 0, 2**31-1), (3, 50000, -60000)],
    'straight': OVERLAP,
    'premultiplied': OVERLAP,
    'rotate-crop': [(2, -29, 8), (3, 23, -7), (3, 68, 39)],
    'mixed-depth': OVERLAP,
    'mixed-alpha10': OVERLAP,
    'mixed-alpha12': OVERLAP,
    'child-rotate': [(1, -29, 8), (2, 23, -7), (2, 68, 39)],
    'child-grid': [(1, -29, 8), (2, 23, -7), (2, 68, 39)],
}
ASSOCIATIONS = ('opaque', 'straight', 'premultiplied')


def compare(folder, codec, chroma, bits, variant, association):
    original = variant.startswith('child-')
    layers = LAYERS[variant]
    size = (63, 55) if variant == 'clip' else (141, 103)
    w, h = (93, 129) if variant == 'rotate-crop' else size
    alpha = association != 0
    mask_bits = bits
    if variant == 'rotate-crop':
        mask_bits = 12 if bits == 8 else 8
    elif variant.startswith('mixed-alpha'):
        mask_bits = int(variant.removeprefix('mixed-alpha'))
    opacity = (0 if variant in ('clip', 'outside', 'rotate-crop') else
               0x8000 if alpha or original else 0xffff)
    bg = (0x12ff, 0x8071, 0xf83a, opacity)
    # Check both readers against the requested layout. The C API exposes
    # the raw descriptor, while the Rust reader reports the parsed fields.
    ref = run(folder, [ORIGINAL, 'overlay', codec, '0', str(bits)])
    rust = run(folder, [RUST, 'read', codec, '0', str(bits)])
    primary = 5 if variant == 'child-grid' else (4 if alpha else 3) if original else 1
    graph = [primary, w, h, len(layers)]
    offsets = []
    for item, x, y in layers:
        top = item == (2 if original else 3)
        graph.extend([item, int(top and alpha), int(top and association == 2)])
        offsets.extend([x, y])
    require(list(map(int, ref)) == list(map(int, rust)) == graph, f'layout: {ref}, {rust}, {graph}')
    wide = variant == 'long'
    spec = struct.pack('>BB4H' + ('II' if wide else 'HH') + ('i' if wide else 'h')*len(offsets),
                       0, int(wide), *bg, *size, *offsets)
    require((folder/'descriptor').read_bytes() == spec, 'unexpected iovl fields')
    fields = (folder/'descriptor.rust').read_text().split()
    require(list(map(int, fields)) == [*size, *bg, *offsets], 'descriptor interpretation')
    for name, unit in [('rgb8', 1), ('wide', 2)]:
        if unit == 2 and bits == 8:
            continue
        encoded = (folder/(name+'.rust')).read_bytes()
        expected = (folder/(name+'.ref')).read_bytes()
        require(len(encoded) == len(expected) == w*h*3*unit, f'{name} length')
        if encoded != expected:
            pos = next(i for i, (a, b) in enumerate(zip(encoded, expected)) if a != b)
            raise ValueError(f'{name} mismatch at byte {pos}, Rust {encoded[pos]}, libheif {expected[pos]}')
        if variant == 'outside' and (bits == 8 or unit == 2):
            pixel = b''.join((v >> (16-bits)).to_bytes(unit, 'little') for v in bg[:3])
            require(encoded == pixel*(w*h), 'outside placements modified background')
    return dict(codec=codec, writer='libheif' if original else 'rust', variant=variant,
                sampling=SAMPLING[chroma], bits=bits, second_bits=8 if variant.startswith('mixed-') else bits,
                alpha=ASSOCIATIONS[association], alpha_bits=mask_bits if alpha else '',
                background_alpha=opacity, offset_bits=32 if wide else 16, layers=len(layers),
                width=w, height=h, descriptor_equal=True, graph_equal=True, rgb8_equal=True,
                wide_equal=True if bits > 8 else '', threads_1_4_equal=True)


def suite():
    for codec, (chroma, bits) in product(('heic', 'avif'), PROFILES):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            run(root, [RUST, 'write', codec, str(chroma), str(bits)])
            for variant in LAYERS:
                if variant.startswith('child-') or (variant.startswith('mixed-') and bits == 8):
                    continue
                folder = root/variant
                folder.mkdir()
                (root/f'{variant}.heif').rename(folder/'overlay.heif')
                association = {'straight': 1, 'premultiplied': 2, 'rotate-crop': 1,
                               'mixed-alpha10': 1, 'mixed-alpha12': 1}.get(variant, 0)
                try:
                    yield compare(folder, codec, chroma, bits, variant, association)
                except Exception as exc:
                    raise ValueError((codec, SAMPLING[chroma], bits, variant)) from exc
            reference = (root/'overlap/rgb8.ref').read_bytes()
            require(reference != (root/'reverse/rgb8.ref').read_bytes(), 'layer order not exercised')
            require(reference == (root/'long/rgb8.ref').read_bytes(), 'outside long offsets changed output')
    for codec, bits, mode in product(('heic', 'avif'), (8, 10, 12), range(4)):
        variant = 'child-grid' if mode == 3 else 'child-rotate'
        assoc = mode if mode < 3 else 0
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            try:
                run(folder, [ORIGINAL, 'overlay-write', codec, str(mode), str(bits)])
                yield compare(folder, codec, 3, bits, variant, assoc)
            except Exception as exc:
                raise ValueError((codec, bits, variant, ASSOCIATIONS[assoc])) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if sys.byteorder != 'little':
        parser.error('little-endian libheif reference required')
    rows = list(suite())
    save(args.output, rows)
    print(f"{len(rows)} overlays, {sum(r['writer']=='libheif' for r in rows)} from libheif, "
          f"{sum(r['layers'] for r in rows)} placements, {sum(r['bits'] > 8 for r in rows)} wide RGB")


if __name__ == '__main__':
    main()
