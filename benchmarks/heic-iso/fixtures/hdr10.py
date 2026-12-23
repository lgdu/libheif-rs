#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build four synthetic 10-bit reverse controls offline from local T01.

Point LD_LIBRARY_PATH at the upstream libraries for the reference worker.
Use NumPy and a pinned 10-bit x265 CLI. No downloads or photo redistribution.
The base is deliberately graded to four times SDR white and the original
gain data is reused to exercise the maths, not to reproduce an SDR master.
"""
from argparse import ArgumentParser
import os
from pathlib import Path
import re
from struct import pack, unpack_from
import subprocess
import sys

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import variants
from seine import box

WIDTH, HEIGHT = 3840, 2160
TW, TH = 960, 544
ZERO = bytes(4)


def signal(rgb, transfer):
    # sRGB EOTF, D65 BT.709 -> BT.2020, 203 cd/m² reference white.
    # Use component operations instead of architecture-dependent BLAS.
    x = np.arange(256, dtype=np.float64) / 255
    linear = np.where(x <= .04045, x / 12.92, ((x + .055) / 1.055)**2.4)
    r, g, b = linear[rgb.transpose(2, 0, 1)]
    light = (4 * 203) * np.array([
        .6274038959*r + .3292830384*g + .0433130657*b,
        .0690972894*r + .9195403951*g + .0113623156*b,
        .0163914389*r + .0880133079*g + .8955952532*b])
    if transfer == 16:
        p = (light / 10000)**(2610/16384)
        return ((3424/4096 + (2413/128)*p) / (1 + (2392/128)*p))**(2523/32)
    # BT.2100 HLG inverse OOTF (1000 cd/m² display, system gamma 1.2).
    display = light / 1000
    y = .2627*display[0] + .6780*display[1] + .0593*display[2]
    scene = display * np.maximum(y, 1e-30)**(1/1.2 - 1)
    a, b, c = .17883277, .28466892, .55991073
    return np.where(scene <= 1/12, np.sqrt(3*scene),
                    a*np.log(np.maximum(12*scene-b, 1e-30)) + c)


def yuv420(tile, transfer):
    r, g, b = signal(tile, transfer)
    y = .2627*r + .6780*g + .0593*b

    def plane(data):
        return np.floor(data + .5).astype('<u2').tobytes()

    def chroma(diff):
        # Centred 2x2 box filter, limited-range 10-bit BT.2020 NCL.
        mean = (diff[::2,::2]+diff[::2,1::2]+diff[1::2,::2]+diff[1::2,1::2]) / 4
        return plane(512 + 896*mean)

    return plane(64 + 876*y) + chroma((b-y)/1.8814) + chroma((r-y)/1.4746)


def encode(exe, tile, transfer):
    # EOF after one frame. Explicit "--frames 1" would select the Range
    # Extensions Main 10 Intra profile in x265 instead of Main 10.
    annex = subprocess.check_output([
        str(exe), '--input-res', f'{TW}x{TH}', '--input-csp', 'i420', '--input-depth', '10',
        '--output-depth', '10', '--fps', '1', '--preset', 'ultrafast',
        '--pools', 'none', '--frame-threads', '1', '--no-asm', '--no-wpp', '--no-info', '--no-progress',
        '--log-level', 'error', '--range', 'limited', '--colorprim', '9', '--transfer',
        str(transfer), '--colormatrix', '9', '--qp', '22', '--output', '-', '-'],
        input=yuv420(tile, transfer))
    nals = re.split(b'\x00\x00+\x01', annex)
    if nals[0] or any(len(n) < 3 for n in nals[1:]):
        raise ValueError('expected Annex B')
    types = [(n[0] >> 1) & 63 for n in nals[1:]]
    if types[:3] != [32,33,34] or types[-1] not in (19,20) or any(k != 39 for k in types[3:-1]):
        raise ValueError('expected VPS, SPS, PPS and a single IDR')
    # One temporal layer, Main 10, 4:2:0, 4-byte NAL lengths. Copy PTL
    # directly from the RBSP (after two NAL header bytes and one SPS byte).
    sps = nals[2].replace(b'\0\0\3', b'\0\0')
    if sps[2] != 1 or sps[3] & 31 != 2:
        raise ValueError('expected x265 Main 10 SPS')
    hvcc = b'\1' + sps[3:15] + bytes.fromhex('f000 fc fd fa fa 0000 0f 03')
    for kind, nal in zip(types[:3], nals[1:4]):
        hvcc += pack('>BHH', kind | 128, 1, len(nal)) + nal
    return hvcc, pack('>I', len(nals[-1])) + nals[-1]


def make(source, transfer, alternate, config, tiles):
    v = variants.variant(source, 'X01' if alternate else 'R01')
    # Keep the original gain slices and 2x2 gain grid. Omit unrelated
    # T01 vendor metadata, thumbnails and content-light declarations.
    maps = []
    for i in range(5, 9):
        offset, length = unpack_from('>II', source, 379+20*i)
        if offset < 2178 or not length or offset+length > len(source):
            raise ValueError('unexpected T01 gain tile')
        maps.append(source[offset:offset+length])
    def size(w, h):
        return box(b'ispe', ZERO, pack('>II', w, h))

    properties = [
        size(WIDTH, HEIGHT), size(TW, TH), box(b'hvcC', config),
        variants.nclx(9, transfer, 9), box(b'pixi', ZERO, bytes([3,10,10,10])),
        size(1920,1080), size(960,540), source[1420:1815], source[1835:1854],
        box(b'pixi', ZERO, bytes([3,8,8,8])), v[1938:1957]]
    items = [(b'grid', pack('>IHH', 0x303, WIDTH, HEIGHT), [1,132,5])]
    items.extend((b'hvc1', t, [2,131,132,5]) for t in tiles)
    items.extend((b'hvc1', t, [7,136,137,10]) for t in maps)
    items += [(b'grid', source[107:115], [6,137,10]),
              (b'tmap', v[115:257], [1,139,10])]
    iinf = ZERO + pack('>H', len(items))
    ipma = ZERO + pack('>I', len(items))
    idat, mdat = bytearray(), bytearray()
    locations = []
    for i, (kind, data, refs) in enumerate(items, 1):
        iinf += box(b'infe', pack('>IHH4sB', 2<<24 | (i != 1), i, 0, kind, 0))
        ipma += pack('>HB', i, len(refs)) + bytes(refs)
        local = kind != b'hvc1'
        store = idat if local else mdat
        locations.append((i, local, len(store), len(data)))
        store.extend(data)

    def dimg(item, children):
        return box(b'dimg', pack('>HH', item, len(children)),
                   b''.join(pack('>H', i) for i in children))

    def header(start):
        iloc = pack('>IHH', 1<<24, 0x4400, len(items))
        for i, local, pos, length in locations:
            iloc += pack('>HHHHII', i, local, 0, 1, pos if local else start+pos, length)
        return box(b'meta', ZERO, box(b'hdlr', bytes(8), b'pict', bytes(13)),
                   box(b'pitm', ZERO, pack('>H', 1)), box(b'iinf', iinf), box(b'iloc', iloc),
                   box(b'iref', ZERO, dimg(1, range(2,18)), dimg(22, range(18,22)), dimg(23, [1,22])),
                   box(b'iprp', box(b'ipco', *properties), box(b'ipma', ipma)), box(b'idat', idat))

    ftyp = box(b'ftyp', b'heic', ZERO, b'mif1heictmap')
    return ftyp + header(len(ftyp)+len(header(0))+8) + box(b'mdat', mdat)


def main():
    p = ArgumentParser(description=__doc__)
    p.add_argument('--worker', type=Path, required=True)
    p.add_argument('--x265', type=Path, required=True)
    p.add_argument('source', type=Path)
    p.add_argument('output', type=Path)
    args = p.parse_args()
    os.umask(0o077)
    with args.source.open('rb') as f:
        src = f.read(variants.SIZE + 1)
        variants.validate(src)
        f.seek(0)
        raw = subprocess.check_output([args.worker.resolve(), '1', 'rgb'], stdin=f)
    rgb = np.frombuffer(raw, np.uint8).reshape(HEIGHT, WIDTH, 3)
    rgb = np.pad(rgb, ((0, 4*TH-HEIGHT), (0,0), (0,0)), mode='edge')
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    for transfer, prefix in ((16,'Q'), (18,'L')):
        tiles = []
        for y in range(0, HEIGHT, TH):
            for x in range(0, WIDTH, TW):
                config, data = encode(args.x265.resolve(), rgb[y:y+TH,x:x+TW], transfer)
                if tiles and config != first:
                    raise ValueError('inconsistent tile headers')
                first = config
                tiles.append(data)
        for alternate in (False, True):
            name = prefix + ('02' if alternate else '01')
            with (args.output/(name+'.heic')).open('xb') as f:
                f.write(make(src, transfer, alternate, config, tiles))
            print(name, 'synthetic Main 10 control', flush=True)


if __name__ == '__main__':
    main()
