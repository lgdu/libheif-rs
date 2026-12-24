#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read ordered transforms on odd-sized coded primaries and their masks."""
import argparse
from functools import cache
from itertools import product
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, WORK, require, run
from native import SAMPLING, compare_files, coverage, save, source

RUST = WORK/'debug/image-orientation'
W, H = 95, 63
MODES = ('opaque', 'straight', 'premultiplied')
EXIF = ('', 'm1', 'r180', 'm0', 'r270 m1', 'r270', 'r270 m0', 'r90')
VARIANTS = (*map(str, range(1, 9)), 'crop-first', 'rotate-first')


def properties(variant, codec):
    # HEVC has a one-pixel right and bottom pad. The quarter turn moves
    # the right pad to the top, so the next aperture starts one row later.
    coded = (96, 64) if codec == 'heic' else (W, H)
    if variant == 'crop-first':
        ops = ['c3,5,87,53', 'r90', 'm0']
    elif variant == 'rotate-first':
        ops = ['r90', f'c3,{5+coded[0]-W},53,87', 'm1']
    else:
        ops = (['c0,0,95,63'] if coded != (W, H) else []) + EXIF[int(variant)-1].split()
    return [*map(str, coded), str(len(ops)), *ops]


@cache
def geometry(variant):
    """Independent source indices for every displayed luma and alpha sample."""
    if variant == 'crop-first':
        return 53, 87, [(x+5)*W + (y+3) for y, x in product(range(87), range(53))]
    if variant == 'rotate-first':
        return 53, 87, [(55-x)*W + (89-y) for y, x in product(range(87), range(53))]
    exif = int(variant)
    w, h = (H, W) if exif >= 5 else (W, H)
    indices = []
    for y, x in product(range(h), range(w)):
        u, v = (y, x) if exif >= 5 else (x, y)
        if exif in (2, 3, 7, 8):
            u = W-1-u
        if exif in (3, 4, 6, 7):
            v = H-1-v
        indices.append(v*W+u)
    return w, h, indices


def verify(displayed, raw, bits, offsets):
    unit = 'B' if bits == 8 else 'H'
    actual, source = (memoryview(data).cast(unit) for data in (displayed, raw))
    require(all(actual[i] == source[pos] for i, pos in enumerate(offsets)), 'source geometry')


def compare(folder, codec, chroma, depth, alpha, mode, variant, raw=None, mask=None):
    rust = run(folder, [RUST, 'read', codec])
    ref = run(folder, [ORIGINAL, 'orientation', codec, str(alpha), str(depth)])
    require(rust == ref, f'properties, association and output layout: {rust} vs {ref}')
    props = properties(variant, codec)
    expected = props if not alpha else [*props, *props, str(alpha), str(int(mode == 2))]
    require([s.decode() for s in ref[:-4]] == expected, f'unexpected properties: {ref} vs {expected}')
    w, h, locations = geometry(variant)
    width, height, sampling, bits = map(int, ref[-4:])
    require((width, height, bits) == (w, h, depth), 'display geometry')
    # All colour channels and optional alpha are concatenated in planes.*.
    # rgb.* is RGB(A)8 or RGB(A) LE at the native depth. Opaque high-depth
    # images additionally exercise the packed RGB8 downconversion path.
    compare_files(folder, 0, 0, depth if not alpha else 8, True)
    if raw is not None:
        image = (folder/'planes.ref').read_bytes()
        verify(image[:w*h*(1 if depth == 8 else 2)], raw, depth, locations)
        if alpha:
            size = w*h*(1 if alpha == 8 else 2)
            verify(image[-size:], mask, alpha, locations)
    return dict(codec=codec, writer='rust' if raw is not None else 'libheif', variant=variant,
                source=SAMPLING[chroma], bits=depth, alpha=MODES[mode], alpha_bits=alpha or '',
                coded_width=props[0], coded_height=props[1], transforms=' '.join(props[3:]),
                width=w, height=h, output=SAMPLING[sampling], properties_equal=True,
                planes_equal=True, alpha_equal=True if alpha else '',
                packed_equal=True, rgb8_equal=True if not alpha else '',
                threads_1_4_equal=True, packets_equal=True if raw is not None else '',
                source_y_equal=True if raw is not None else '',
                source_alpha_equal=True if mask else '')


def fixtures(folder, codec, chroma, bits):
    # Every depth covers all four sampling modes. The 4:2:2 input uses
    # different mask precision; the premultiplied 4:4:4 input is neutral.
    mode = (0, 0, 1, 2)[chroma]
    alpha = (12 if bits == 8 else 8) if mode == 1 else (bits if mode else 0)
    raw = source(chroma, bits, 13, W, H)
    mask = coverage(alpha, W, H) if alpha else None
    if mode == 2:
        unit = 'B' if bits == 8 else 'H'
        values = memoryview(raw).cast(unit)
        for i, opacity in enumerate(memoryview(mask).cast(unit)):
            values[i] = opacity*3//5
            values[W*H+i] = values[2*W*H+i] = 1 << (bits-1)
    if mask:
        (folder/'mask').write_bytes(mask)
    (folder/'source').write_bytes(raw)
    args = (chroma, bits, 13, W, H, alpha, int(mode == 2))
    run(folder, [RUST, 'write', codec, *map(str, args)])
    for variant in VARIANTS:
        (folder/f'{variant}.heif').replace(folder/'image.heif')
        try:
            yield compare(folder, codec, chroma, bits, alpha, mode, variant, raw, mask)
        except Exception as exc:
            raise ValueError(('rust', codec, args, variant)) from exc


def suite():
    for codec, bits in product(('heic', 'avif'), (8, 10, 12)):
        for chroma in range(4):
            with TemporaryDirectory() as tmp:
                yield from fixtures(Path(tmp), codec, chroma, bits)
        for exif, mode in product(VARIANTS[:8], range(3)):
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                try:
                    run(folder, [ORIGINAL, 'orientation-write', codec, exif, str(bits), str(mode)])
                    yield compare(folder, codec, 3, bits, bits if mode else 0, mode, exif)
                except Exception as exc:
                    raise ValueError(('libheif', codec, bits, mode, exif)) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian libheif reference required')
    rows = list(suite())
    require(len(rows) == 384, 'orientation coverage')
    save(args.output, rows)
    print(f"{len(rows)} oriented profiles, {sum(r['writer']=='libheif' for r in rows)} from libheif, "
          f"{sum(bool(r['alpha_bits']) for r in rows)} with Alpha, "
          f"{sum(r['bits']>8 for r in rows)} high-depth packed results")


if __name__ == '__main__':
    main()
