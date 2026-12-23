#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read actual incremental Grid outputs with libheif. No box editing."""
import argparse
from functools import cache
from itertools import product
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, require, run
from native import ALPHA_PROFILES, RUST, compare, coverage, save, source

W, H = 172, 166
SHAPES = {
    'incremental': (W, H),
    'crop-rotate': (154, 160),
    'rotate-clap': (156, 162),
    'child-mixed': (W, H),
    'child-crop-rotate': (W, H),
    'combined': (154, 160),
}


def source_index(name, x, y):
    """Independent destination-to-source mapping for the writer.rs fixtures."""
    # Undo the parent transforms in reverse order. The rotated fractional
    # aperture starts at (3.5, 5.5), rounded to (3, 6) by libheif 1.23.7.
    if name == 'crop-rotate':
        x, y = y+6, x+2
    elif name == 'rotate-clap':
        x, y = W-1-(y+6), x+3
    elif name == 'combined':
        x, y = 159-y+4, H-1-(x+6)
    # Undo the per-slot transforms on the padded 96 by 96 source tiles.
    if name in ('child-mixed', 'child-crop-rotate', 'combined'):
        side = 96 if name == 'child-mixed' else 88
        col, u = divmod(x, side)
        row, v = divmod(y, side)
        if name == 'child-mixed':
            origins = ((95-u, v), (95-u, 95-v), (u, 95-v), (u, v))
        else:
            origins = ((87-v+2, u+4), (v+4, 95-u-2), (v+2, 87-u+4), (95-v-4, u+2))
        u, v = origins[2*row+col]
        x, y = col*96+u, row*96+v
    # The writer repeats the outermost visible sample on each padded axis.
    return min(y, H-1)*W + min(x, W-1)


@cache
def positions(name):
    w, h = SHAPES[name]
    return [source_index(name, x, y) for y, x in product(range(h), range(w))]


def verify_plane(data, expected, bits, name):
    unit = 'B' if bits == 8 else 'H'
    src, dst = (memoryview(buf).cast(unit) for buf in (expected, data))
    require(all(dst[i] == src[j] for i, j in enumerate(positions(name))), 'source placement')


def packets(path):
    # The canonical writer places the grid descriptors and the compressed
    # colour/coverage samples together in a single final mdat.
    data = path.read_bytes()
    offset = 0
    for kind in (b'ftyp', b'meta', b'mdat'):
        require(data[offset+4:offset+8] == kind, 'top-level box order')
        start = offset+8
        offset += int.from_bytes(data[offset:offset+4], 'big')
    require(offset == len(data) and start < offset, 'payload length')
    return data[start:]


def check_alpha_crops(folder, row, alpha):
    # A joint crop with an odd horizontal offset promotes limited-range
    # 4:2:0 to 4:4:4 and aligns the mask precision to the colour depth.
    # The reference also crops the independent monochrome auxiliary, so
    # compare() checks the native-depth samples before this conversion.
    changes = []
    if alpha:
        lines = (folder/'alpha-depth-changes').read_text().splitlines()
        changes = [tuple(map(int, line.split())) for line in lines]
    expected = [(0, 0, 10), (0, 1, 10)] if (
        alpha and row['variant'] == 'rotate-clap' and row['source'] == '420') else []
    require(changes == expected, 'joint Alpha crop depth')
    samples = 0
    for x, y, _ in changes:
        tag = f'{x}-{y}'
        joint = memoryview((folder/(tag+'.joint')).read_bytes()).cast('H')
        native = (folder/(tag+'-visible.rust')).read_bytes()
        unit = 'B' if alpha == 8 else 'H'
        mask = memoryview(native).cast(unit)[-len(joint):]
        require(len(mask) == len(joint) > 0, 'joint Alpha crop length')
        for value, code in zip(mask, joint):
            target = value >> 2 if alpha == 12 else (value << 2) | (value >> 6)
            require(code == target, 'joint Alpha crop quantization')
        samples += len(joint)
    row['native_clipped_tiles_equal'] = row.pop('clipped_tiles_equal')
    row.update(joint_clipped_tiles_equal=not changes, joint_alpha_depth_changes=len(changes),
               joint_changed_depth=changes[0][2] if changes else '', joint_alpha_samples=samples)


def cases(folder, codec, chroma, bits, transfer, alpha, prem):
    raw = source(chroma, bits, transfer, W, H)
    mask = coverage(alpha, W, H, x_step=18) if alpha else bytearray()
    if alpha:
        (folder/'mask').write_bytes(mask)
    (folder/'source').write_bytes(raw)
    args = (chroma, bits, transfer, W, H, alpha, prem)
    run(folder, [RUST, 'writer', codec, *map(str, args)])
    base = packets(folder/'incremental.heif')
    for name, size in SHAPES.items():
        try:
            (folder/f'{name}.heif').replace(folder/'grid.heif')
            require(packets(folder/'grid.heif') == base, 'changed coded data')
            original = raw+mask if name == 'incremental' else None
            row = compare(folder, codec, chroma, bits, transfer, name, original, alpha, prem, writer=True)
            check_alpha_crops(folder, row, alpha)
            require((row['width'], row['height']) == size and row['tiles'] == 4, 'image dimensions')
            ref = (folder/'planes.ref').read_bytes()
            # Upsampling limited-range input promotes the signal through RGB
            # in libheif. Compare such Y samples against Rust only.
            luma = transfer == 13 or row['output'] != '444'
            if luma:
                verify_plane(ref, raw, bits, name)
            if alpha:
                verify_plane(ref[-len(positions(name))*(1 if alpha == 8 else 2):], mask, alpha, name)
            row.update(source_y_equal=True if luma else '', source_alpha_equal=True if alpha else '',
                       mdat_equal=True if name != 'incremental' else '')
            if alpha:
                row.update(rgb8_equal='', wide_equal='')
            else:
                row.update(alpha_bits='', premultiplied='', association_equal='')
            yield row
        except Exception as exc:
            raise ValueError((codec, args, name)) from exc


def suite():
    # Exercise mixed coverage depths, both associations and both HDR transfers.
    for codec, profile, transparent in product(('heic', 'avif'), ALPHA_PROFILES, (False, True)):
        chroma, bits, transfer, alpha, prem = profile
        with TemporaryDirectory() as tmp:
            yield from cases(Path(tmp), codec, chroma, bits, transfer,
                             alpha if transparent else 0, prem if transparent else 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian libheif reference required')
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        ref = run(folder, [ORIGINAL, 'concat', '-', '-', '-'])
        require(len(ref) == 100 and ref == run(folder, [RUST, 'concat']), 'orientation composition')
        for codec, value in product(('avif', 'heic'), range(1, 9)):
            run(folder, [ORIGINAL, 'write', codec, str(value), 'even'])
            run(folder, [RUST, 'orientation', codec, str(value)])
    print('64 orientations and 36 invalid pairs, 16 Exif property sequences matched')
    rows = list(suite())
    require(len(rows) == 144 and sum(bool(r['alpha_bits']) for r in rows) == 72, 'incomplete comparisons')
    require(sum(r['joint_alpha_depth_changes'] for r in rows) == 8, 'missing joint crop checks')
    save(args.output, rows)
    print(f"{len(rows)} incremental grids, {sum(r['tiles'] for r in rows)} full and clipped tiles, "
          f"{sum(bool(r['source_alpha_equal']) for r in rows)} source Alpha matches, "
          f"{sum(r['joint_alpha_samples'] for r in rows)} joint Alpha conversions")


if __name__ == '__main__':
    main()
