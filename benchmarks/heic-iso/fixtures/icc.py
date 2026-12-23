#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Create two matrix/TRC controls from the exact T01 layout, locally only."""
import argparse
import os
from pathlib import Path
from struct import pack, pack_into, unpack_from
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import variants


def profile(sampled):
    def xyz(*v):
        return pack('>4sIiii', b'XYZ ', 0, *(round(x * 65536) for x in v))

    def text(s):
        data = s.encode('utf-16-be')
        return pack('>4sIII4sII', b'mluc', 0, 1, 12, b'enUS', len(data), 28) + data

    knots = [round(65535 * (i/256)**2.1) for i in range(257)] if sampled else [563]
    curve = pack('>4sII', b'curv', 0, len(knots)) + pack(f'>{len(knots)}H', *knots)
    white = xyz(0.9642, 1, 0.8249)
    tags = {b'desc': text('T01 sampled' if sampled else 'T01 gamma'),
            b'cprt': text('LGPL-3.0-or-later'), b'wtpt': white,
            b'rXYZ': xyz(0.436041, 0.222485, 0.013920),
            b'gXYZ': xyz(0.385113, 0.716905, 0.097067),
            b'bXYZ': xyz(0.143046, 0.060610, 0.713913),
            b'rTRC': curve, b'gTRC': curve, b'bTRC': curve}
    data = bytearray(132 + 12*len(tags))
    pack_into('>I4s4s4s6H4s', data, 8, 0x04300000, b'mntr', b'RGB ', b'XYZ ',
              2026, 1, 1, 0, 0, 0, b'acsp')
    data[68:80] = white[8:]
    pack_into('>I', data, 128, len(tags))
    offsets = {}
    for i, (name, tag) in enumerate(tags.items()):
        if tag not in offsets:
            offsets[tag] = len(data)
            data += tag + bytes(-len(tag) % 4)
        pack_into('>4sII', data, 132+12*i, name, offsets[tag], len(tag))
    pack_into('>I', data, 0, len(data))
    return data


def variant(source, sampled):
    variants.validate(source)
    data = bytearray(source)
    if (data[1957:1965] != pack('>I4s', 95, b'ipma')
            or data[2001:2009] != bytes.fromhex('0005058305040687')
            or data[351:367] != bytes.fromhex('00000100696c6f63010000004440000c')):
        raise ValueError('unexpected T01 properties or offsets')
    icc = profile(sampled)
    prop = pack('>I4s4s', 12+len(icc), b'colr', b'prof') + icc
    delta = len(prop) + 1
    for pos, extra in ((32, delta), (913, delta), (921, len(prop)), (1957, 1)):
        pack_into('>I', data, pos, unpack_from('>I', data, pos)[0]+extra)
    for i in range(12):
        pos = 367+20*i
        item, method, ref, base, count, offset, size = unpack_from('>HHHIHII', data, pos)
        if item != i+1 or ref or base or count != 1 or method not in (0, 1):
            raise ValueError('unexpected T01 extent')
        if not method:
            if offset < 2178 or offset+size > len(data):
                raise ValueError('unexpected mdat extent')
            pack_into('>I', data, pos+12, offset+delta)
    # Unspecified transfer in both NCLX and VUI. Keep the original matrix.
    data[1344:1363] = variants.nclx(1, 2)
    for start in variants.SPS_STARTS:
        data[start+31] = 2 << 1
    data[2003] = 6
    data[2009:2009] = bytes([17])
    data[1957:1957] = prop
    return data


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    args.output.mkdir(parents=True, exist_ok=False)
    for name in ('C01', 'C02'):
        (args.output / (name+'.heic')).write_bytes(variant(args.source.read_bytes(), name == 'C02'))
