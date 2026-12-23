#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Make synthetic ISO 21496-1 branch controls from the local OpenHarmony T01.

The original 8-bit HEVC slices are deliberately reused as code values. PQ
cases change their interpretation, not their encoding or scene brightness.
Do not treat these derived inputs as native HDR photos or colour references.
No downloads, names, source fingerprints or pixel data in the source tree.
"""
from argparse import ArgumentParser
import os
from pathlib import Path
from struct import pack, pack_into

# This is a fixture recipe for one specific layout, not a general HEIF editor.
# All edits preserve item lengths, association order, offsets and orientation.
SIZE = 903124
NAMES = ('F01', 'R01', 'G01', 'X01', 'Y01')
BASE_COLOUR = 1344
ALT_COLOUR = 1938
TMAP = 115
SPS_STARTS = (994, 1085, 1176, 1267)


def nclx(primaries, transfer, matrix=5, limited=True):
    return pack('>I4s4sHHHB', 19, b'colr', b'nclx', primaries, transfer, matrix,
                0 if limited else 128)


def validate(source):
    # Verify the complete set of fields used as landmarks for this recipe.
    def expect(pos, value):
        if source[pos:pos+len(value)] != value:
            raise ValueError(f'expected T01 layout at byte {pos}')

    if len(source) != SIZE:
        raise ValueError('unexpected T01 size')
    expect(0, pack('>I4s4s', 32, b'ftyp', b'heic'))
    expect(32, pack('>I4s', 2138, b'meta'))
    expect(91, pack('>I4sIIHH', 260, b'idat', 0x0101, 3840 << 16 | 2160, 0, 0x101))
    expect(111, pack('>HH', 1920, 1080))
    expect(TMAP, bytes(5) + b'\xc0' + pack('>IIII', 0, 1000000, 2300448, 1000000))
    expect(929, pack('>I4s', 395, b'hvcC'))
    # HEVC SPS VUI bit 215 begins the colour triplet (RBSP with NAL header).
    # Two surrounding bits share bytes with the adjacent syntax elements.
    # In each 45-byte escaped record the relevant bytes start at offset 30.
    for start in SPS_STARTS:
        expect(start-2, b'\x00\x2d\x42\x01')
        expect(start+30, b'\x02\x1a\x0a')
    expect(BASE_COLOUR, nclx(1, 13))
    expect(1411, pack('>I4sB', 9, b'irot', 0))
    expect(1835, nclx(2, 2, limited=False))
    expect(ALT_COLOUR, nclx(9, 18, 9))
    for pos, width, height in ((1379, 3840, 2160), (1870, 1920, 1080), (1902, 3840, 2160)):
        expect(pos, pack('>I4sIII', 20, b'ispe', 0, width, height))
    expect(2104, pack('>I4sHHHH', 16, b'dimg', 11, 2, 5, 10))
    expect(2170, pack('>I4s', SIZE - 2170, b'mdat'))


def variant(source, name):
    validate(source)
    if name not in NAMES:
        raise ValueError('unknown control')
    data = bytearray(source)
    if name in ('F01', 'X01', 'Y01'):
        # Two rows and columns of 960x540 gain tiles. Crop only the visible
        # extents of the last row/column. The scale is exactly 24/11.
        pack_into('>HH', data, 111, 1760, 990)
        pack_into('>II', data, 1882, 1760, 990)
    if name in ('R01', 'X01'):
        # Profile shared by the primary grid and its four tiles. Preserve
        # the YCbCr decoding matrix and range in both container and VUI.
        data[BASE_COLOUR:BASE_COLOUR+19] = nclx(9, 16)
        for start in SPS_STARTS:
            data[start+30:start+32] = bytes((9 << 1, 16 << 1))
        pack_into('>IIII', data, TMAP+6, 2, 1, 0, 1)
        data[ALT_COLOUR:ALT_COLOUR+19] = nclx(1, 13)
    if name in ('G01', 'X01', 'Y01'):
        data[TMAP+5] &= ~0x40  # Use tmap primaries, not the auxiliary's.
        data[ALT_COLOUR:ALT_COLOUR+19] = nclx(12, 13)
    if name == 'Y01':
        # Test only. Vary both offsets and gamma independently per channel.
        for c, gamma in enumerate((750, 900, 1000)):
            pack_into('>IIiIiI', data, TMAP+22+40*c+16, gamma, 1000,
                      1+c, 10000, 5-c, 10000)
    return data


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    with args.source.open('rb') as f:
        source = f.read(SIZE+1)
    validate(source)
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    for name in NAMES:
        with (args.output/(name+'.heic')).open('xb') as f:
            f.write(variant(source, name))
        print(name, 'synthetic control')


if __name__ == '__main__':
    main()
