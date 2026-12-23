#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Native Grid planes, transformed children and whole-image chroma against libheif.

Only the Rust writer's canonical grid layout is edited here. Add transformative
properties and adjust the visible canvas without re-encoding any codec packet.
"""
import argparse
import csv
from itertools import product
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory

from check import ORIGINAL, WORK, require, run

RUST = WORK/'debug/grid-native'
SAMPLING = ('400', '420', '422', '444')
DEPTHS = (8, 10, 12)
WIDTH, HEIGHT = 190, 120
ALPHA_PROFILES = [(0, 8, 13, 10, 0), (1, 10, 16, 12, 0), (2, 12, 13, 8, 1),
                  (3, 8, 13, 8, 1), (3, 12, 13, 12, 0), (1, 10, 18, 8, 1)]
ROTATE = (b'irot', b'\x01')
MIRROR = (b'imir', b'\x01')


def clap(w, h, dx=0, dy=0, denominator=1):
    return b'clap', struct.pack('>IIIIiIiI', w, 1, h, 1, dx, denominator, dy, denominator)


def atom(tag, data):
    return struct.pack('>I4s', len(data)+8, tag)+data


def properties(base, size=None, grid=(), tiles=()):
    """Adjust the grid descriptor and ipma of a generated 16-bit-ID fixture."""
    data = bytearray(base)
    meta, iloc, iprp, ipco, ipma, mdat = (data.index(t)-4 for t in
                                        (b'meta', b'iloc', b'iprp', b'ipco', b'ipma', b'mdat'))

    def u32(pos):
        return struct.unpack_from('>I', data, pos)[0]

    def increase(pos, step):
        struct.pack_into('>I', data, pos, u32(pos)+step)

    require(data[iloc+8:iloc+14] == b'\0\0\0\0\x44\0' and data[ipma+8:ipma+12] == bytes(4), 'grid layout')
    count = u32(ipma+12)
    require(struct.unpack_from('>H', data, iloc+14)[0] == count, 'item count')
    require(ipma+u32(ipma) == mdat and u32(iloc+22) == mdat+8, 'grid offset')
    if size:
        require(data[ipco+12:ipco+16] == b'ispe' and u32(iloc+26) == 8, 'canvas layout')
        struct.pack_into('>II', data, ipco+20, *size)
        struct.pack_into('>HH', data, mdat+12, *size)

    n, pos = 0, ipco+8
    while pos < ipma:
        n, pos = n+1, pos+u32(pos)
    require(pos == ipma and ipco+u32(ipco) == ipma, 'properties')
    extra = bytearray()
    index = {}

    def code(prop):
        if prop not in index:
            extra.extend(atom(*prop))
            index[prop] = n+len(index)+1
        return index[prop] | 128

    assoc = bytearray(data[ipma+8:ipma+16])
    pos = ipma+16
    for i in range(count):
        item, length = struct.unpack_from('>HB', data, pos)
        require(item == i+1, 'ordered items')
        ids = data[pos+3:pos+3+length]
        pos += length+3
        ops = grid if i == 0 else (tiles[i-1] if isinstance(tiles, list) else tiles)
        ids.extend(code(prop) for prop in ops)
        assoc.extend(struct.pack('>HB', item, len(ids))+ids)
    require(pos == mdat, 'end of associations')
    replacement = extra+atom(b'ipma', assoc)
    delta = len(replacement) - (mdat-ipma)
    for offset in (meta, iprp):
        increase(offset, delta)
    increase(ipco, len(extra))
    for i in range(count):
        increase(iloc+22+14*i, delta)
    data[ipma:mdat] = replacement
    return bytes(data)


def source(chroma, bits, transfer, width=WIDTH, height=HEIGHT):
    """Asymmetric pattern with chroma variation at tile seams and image borders."""
    result = bytearray()
    for plane in range(1 if chroma == 0 else 3):
        w = (width+1)//2 if plane and chroma in (1, 2) else width
        h = (height+1)//2 if plane and chroma == 1 else height
        for y, x in product(range(h), range(w)):
            code = (x*59 + y*27 + 135*plane + ((x*y) ^ (plane*107))) % (1 << bits)
            if transfer != 13:
                code = 64 + code % (897 if plane else 877)
            result.extend(code.to_bytes(1 if bits == 8 else 2, 'little'))
    return result


def encode(folder, codec, chroma, bits, transfer):
    raw = source(chroma, bits, transfer)
    (folder/'source').write_bytes(raw)
    run(folder, [RUST, 'write', codec, *map(str, (chroma, bits, transfer, WIDTH, HEIGHT))])
    return (folder/'grid.heif').read_bytes(), raw


def variants(base, chroma):
    yield 'plain', base
    yield 'clap-aligned', properties(base, grid=(clap(174, 108, -2, 2),))
    yield 'clap-offset', properties(base, grid=(clap(176, 110, 2, -2),))
    yield 'clap-rotate', properties(base, grid=(clap(176, 110), ROTATE))
    yield 'rotate-clap', properties(base, grid=(ROTATE, clap(110, 176)))
    yield 'child-mixed', properties(base, tiles=[(MIRROR,), (), ((b'irot', b'\x02'),), ((b'imir', b'\x00'),)])
    yield 'child-rotate', properties(base, (120, 190), tiles=(ROTATE,))
    yield 'child-clap-rotate', properties(base, (116, 176), grid=(MIRROR,), tiles=(clap(90, 60), ROTATE))
    if chroma in (1, 2):
        # Drop three trailing rows and columns with a half-pixel offset.
        # A legal even AVIF grid now presents an odd pre-rotation aperture.
        aperture = clap(187, 117, -3, -3, 2)
        yield 'odd-rotate', properties(base, grid=(aperture, ROTATE))
        yield 'odd-mirror', properties(base, grid=(aperture, MIRROR))


def compare_files(folder, cols, rows, depth, rgb, prefix=''):
    files = ['planes']
    if rgb:
        files.append('rgb')
        if depth > 8:
            files.append('rgb8')
    for x, y in product(range(cols), range(rows)):
        files.extend([f'{x}-{y}', f'{x}-{y}-visible'])
    for name in files:
        name = prefix + name
        a = (folder/(name+'.rust')).read_bytes()
        b = (folder/(name+'.ref')).read_bytes()
        require(len(a) == len(b) > 0, name+' length')
        if a != b:
            pos = next(i for i in range(len(a)) if a[i] != b[i])
            raise ValueError(f'{name} differs at byte {pos}, Rust {a[pos]}, libheif {b[pos]}')


def compare(folder, codec, chroma, bits, transfer, variant, raw=None, alpha=0, prem=0, *, writer=False):
    rust = run(folder, [RUST, 'read', codec])
    ref = run(folder, [ORIGINAL, 'writer' if writer else 'native', codec, str(alpha), str(bits)])
    if alpha:
        require(list(map(int, ref[:2])) == [alpha, prem] and ref[:2] == rust[:2], 'alpha flags')
        ref, rust = ref[2:], rust[2:]
    require(rust == ref, f'plane dimensions, layout, depth or tile IDs: {rust} vs {ref}')
    width, height, sampling, depth, cols, rows, tw, th, iw, ih, left, top = map(int, ref[:12])
    require(len(ref) == 12 + cols*rows*9 and depth == bits, 'incomplete plane descriptors')
    compare_files(folder, cols, rows, depth, not alpha)
    if raw is not None:
        require(sampling == chroma and (folder/'planes.ref').read_bytes() == raw, 'source round trip')
    row = dict(codec=codec, variant=variant, source=SAMPLING[chroma], bits=bits, transfer=transfer,
                output=SAMPLING[sampling], width=width, height=height, columns=cols, rows=rows,
                tile_width=tw, tile_height=th, grid_width=iw, grid_height=ih, left_offset=left,
                top_offset=top, tiles=cols*rows, layout_and_ids_equal=True, planes_equal=True,
                full_tiles_equal=True, clipped_tiles_equal=True)
    if alpha:
        row.update(alpha_bits=alpha, premultiplied=bool(prem), association_equal=True)
    else:
        row.update(rgb8_equal=True, wide_equal=True if depth > 8 else '')
    row.update(source_equal=True if raw is not None else '')
    return row


def samples(codec, chroma, bits, transfer):
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        base, raw = encode(folder, codec, chroma, bits, transfer)
        for variant, data in variants(base, chroma):
            (folder/'grid.heif').write_bytes(data)
            try:
                yield compare(folder, codec, chroma, bits, transfer, variant,
                              raw if variant == 'plain' else None)
            except Exception as exc:
                raise ValueError(variant) from exc
        (folder/'base.heif').write_bytes(base)
        run(folder, [RUST, 'incremental', codec])
        yield compare(folder, codec, chroma, bits, transfer, 'incremental', raw)


def suite():
    profiles = [*product(range(4), DEPTHS, [13]), (1, 10, 16), (1, 10, 18)]
    for codec in ('heic', 'avif'):
        for chroma, bits, transfer in profiles:
            try:
                yield from samples(codec, chroma, bits, transfer)
            except Exception as exc:
                raise ValueError((codec, SAMPLING[chroma], bits, transfer)) from exc
        # The reverse direction uses the original writer with an odd 4:2:0
        # canvas and all eight orientations. It does not require box editing.
        for i in range(1, 9):
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                run(folder, [ORIGINAL, 'write', codec, str(i), 'odd'])
                yield compare(folder, codec, 1, 8, '', f'libheif-{i}')


def coverage(alpha, width, height, x_step=19):
    mask = bytearray()
    for y, x in product(range(height), range(width)):
        value = (x*x_step + y*113 + (x ^ y)*17) % (1 << alpha)
        mask.extend(value.to_bytes(1 if alpha == 8 else 2, 'little'))
    return mask


def alpha_suite():
    # The prem flag describes the supplied samples. Native I/O must not
    # alter either colour or independent coverage to set this association.
    for codec in ('heic', 'avif'):
        for chroma, bits, transfer, alpha, prem in ALPHA_PROFILES:
            with TemporaryDirectory() as tmp:
                folder = Path(tmp)
                raw = source(chroma, bits, transfer)
                mask = coverage(alpha, WIDTH, HEIGHT)
                (folder/'source').write_bytes(raw)
                (folder/'mask').write_bytes(mask)
                args = chroma, bits, transfer, WIDTH, HEIGHT, alpha, prem
                try:
                    run(folder, [RUST, 'write', codec, *map(str, args)])
                    yield compare(folder, codec, chroma, bits, transfer, 'alpha', raw+mask, alpha, prem)
                except Exception as exc:
                    raise ValueError((codec, args)) from exc


def save(output, rows):
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open('w', newline='', encoding='utf-8') as f:
        out = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator='\n')
        out.writeheader()
        out.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, help='Run opaque native grid and RGB comparisons')
    parser.add_argument('--alpha-output', type=Path, help='Run independent native alpha comparisons')
    args = parser.parse_args()
    if sys.byteorder != 'little':
        parser.error('little-endian libheif reference required')
    if not args.output and not args.alpha_output:
        parser.error('specify at least one output')
    if args.output:
        rows = list(suite())
        require(len(rows) == 300, 'missing native cases')
        save(args.output, rows)
        print(f"{len(rows)} native grids, {sum(r['tiles'] for r in rows)} full and clipped tiles, "
              f"{sum(bool(r['wide_equal']) for r in rows)} wide RGB, "
              f"{sum(bool(r['source_equal']) for r in rows)} lossless source matches")
    if args.alpha_output:
        rows = list(alpha_suite())
        require(len(rows) == 12, 'missing alpha cases')
        save(args.alpha_output, rows)
        print(f"{len(rows)} native alpha grids, {sum(r['tiles'] for r in rows)} full and clipped tiles")


if __name__ == '__main__':
    main()
