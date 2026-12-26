#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check auxiliary filtering, depth fields and every tile of synthetic grids."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
from struct import pack
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, require

# One synthetic 64x64 gray frame Y=32+64*(x//32)+128*(y//32).
# FFmpeg 7.1.5 MP4 config and sample, no encoder needed at test time:
# libx265 -x265-params pools=none:frame-threads=1:info=0:qp=12
# libaom-av1 -still-picture 1 -crf 12
SAMPLES = {
    'heic': (b'hvc1', b'hvcC',
             '0104080000009fc8000000001ef000fcfcf8f800000f03200001001740010c01ffff'
             '0408000003009fc800000300001e95980921000100274201010408000003009fc800'
             '000300001ec08204165959a4932b9b02000003000200000300321022000100064401c171a112',
             '000000192801ae08f0623eb7f848b481bf879e163ff87b49a527f0b7ce'),
    'avif': (b'av01', b'av1C', '81001c000a0618157ffdb540',
             '0a0618157ffdb5403215130000010000b473f2f70d8526d91ddd3c20692ef0'),
}
# auxC suffixes from benchmarks/sequence/album.py properties(k, b'').
# near=1/2 and far=16 or view 7 and disparities [-2, 30].
DEPTH = {'inverse-z': '0000000e0000000a4e01b105c8f004604080',
         'disparity': '0000000f0000000b4e01b10634228002317880',
         'linear-z': '0000000e0000000a4e01b105c63c01181080',
         'nonlinear': '000000110000000d4e01b1083208a0008c5da20880'}
APPLE = b'urn:com:apple:photo:2020:aux:hdrgainmap\0'
ALPHA = b'urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0'


def atom(name, *parts):
    return pack('>I4s', 8+sum(map(len, parts)), name)+b''.join(parts)


def fixture(codec, case):
    kind, config, header, packet = SAMPLES[codec]
    ftyp = atom(b'ftyp', codec.encode(), bytes(4), codec.encode(), b'mif1')
    hdlr = atom(b'hdlr', bytes(8), b'pict', bytes(13))
    pitm = atom(b'pitm', pack('>IH', 0, 1))
    items, locations, refs, props, associations = [], [], [], [], []
    payload = bytearray()

    def add(extra=(), grid=None, wh=(64, 64), identity=False):
        i = len(items)+1
        item = b'iden' if identity else b'grid' if grid else kind
        items.append(atom(b'infe', pack('>IHH4sB', (2 << 24) | int(i != 1), i, 0, item, 0)))
        fields = [atom(b'ispe', pack('>III', 0, *wh)), atom(b'pixi', bytes(4)+b'\x01\x08')]
        if not identity:
            raw = (pack('>HBBHH', 0, grid[1]-1, grid[0]-1, *wh)
                   if grid else bytes.fromhex(packet))
            locations.append(pack('>4H2I', i, 1, 0, 1, len(payload), len(raw)))
            payload.extend(raw)
        if item == kind:
            fields.append(atom(config, bytes.fromhex(header)))
        fields.extend(extra)
        indices = bytes(i | 128 for i in range(len(props)+1, len(props)+1+len(fields)))
        associations.append(pack('>HB', i, len(fields))+indices)
        props.extend(fields)

    def ref(tag, src, *target):
        refs.append(atom(tag, pack(f'>HH{len(target)}H', src, len(target), *target)))

    def aux(urn):
        add([atom(b'auxC', bytes(4), urn)])
        ref(b'auxl', len(items), 1)

    if case == 'alpha-nested':
        # Color has a 2x1 grid of grids. Alpha is a separately transformed
        # identity over an independent grid. Only full-canvas tiles exist.
        size = (120, 64)
        crop = atom(b'clap', pack('>8I', 112, 1, 56, 1, 0, 1, 0, 1))
        add([crop], grid=(2, 1), wh=size)
        add(grid=(1, 1))
        add([atom(b'irot', b'\x02')], grid=(1, 1))
        add()
        add()
        add([atom(b'auxC', bytes(4), ALPHA), crop, atom(b'imir', b'\x01')],
            identity=True, wh=size)
        add(grid=(2, 1), wh=size)
        add()
        add()
        ref(b'dimg', 1, 2, 3)
        ref(b'dimg', 2, 4)
        ref(b'dimg', 3, 5)
        ref(b'dimg', 6, 7)
        ref(b'dimg', 7, 8, 9)
        ref(b'auxl', 6, 1)
    elif case == 'alpha-crop':
        crop = atom(b'clap', pack('>8I', 56, 1, 48, 1, 0, 1, 0, 1))
        add([crop, atom(b'irot', b'\x01')])
        add([atom(b'auxC', bytes(4), ALPHA), crop, atom(b'irot', b'\x03')])
        ref(b'auxl', 2, 1)
    elif case in DEPTH:
        add()
        add()
        add()
        ref(b'thmb', 3, 1)
        ref(b'thmb', 2, 1)
        aux(ALPHA)
        aux(APPLE)
        urn = (b'urn:mpeg:hevc:2015:auxid:2\0' if codec == 'heic'
               else b'urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0')
        aux(urn+bytes.fromhex(DEPTH[case]))
    else:
        rot = atom(b'irot', b'\x01')
        mirror = atom(b'imir', b'\x01')
        crop = atom(b'clap', pack('>8I', 180, 1, 118, 1, 0, 1, 0, 1))
        add({'grid': [], 'rotate': [rot], 'mirror': [mirror],
             'crop': [crop, rot, mirror], 'alpha': [], 'alpha-portrait': []}[case], grid=(3, 2), wh=(188, 124))
        for index in range(6):
            add([atom(b'irot', bytes([index % 4]))])
        ref(b'dimg', 1, *range(2, 8))
        if case in ('alpha', 'alpha-portrait'):
            turn = [rot] if case == 'alpha-portrait' else []
            add([atom(b'auxC', bytes(4), ALPHA), *turn],
                grid=(2, 3) if turn else (3, 2), wh=(124, 188) if turn else (188, 124))
            for index in range(6):
                add([atom(b'irot', bytes([index % 4]))])
            ref(b'dimg', 8, *range(14, 8, -1))
            ref(b'auxl', 8, 1)
    n = len(items)
    iloc = atom(b'iloc', pack('>IHH', 1 << 24, 0x4400, len(locations)), *locations)
    iinf = atom(b'iinf', pack('>IH', 0, n), *items)
    ipma = atom(b'ipma', pack('>II', 0, n), *associations)
    return ftyp+atom(b'meta', bytes(4), hdlr, pitm, iloc, iinf, atom(b'iref', bytes(4), *refs),
                     atom(b'iprp', atom(b'ipco', *props), ipma), atom(b'idat', payload))


def run(client, library, path):
    env = dict(os.environ, HEIF_RELATIONS_ALL_TILES='1', LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(library.parent), env.get('LD_LIBRARY_PATH')]))
    return subprocess.check_output([client, library, path], env=env, text=True, timeout=30)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET/'c-api/relations')
    parser.add_argument('--prefix', type=Path, default=LIB/'install')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    prefix = args.prefix.absolute()
    libraries = [prefix/'lib/libheif.so.1', args.rust.absolute()]
    require(not libraries[0].samefile(libraries[1]), 'expected two distinct providers')
    args.work.mkdir(exist_ok=True, parents=True)
    rows = []
    with TemporaryDirectory(dir=args.work) as folder:
        client = Path(folder)/'relations'
        consumer = Path(folder)/'consumer'
        for program, standard, source, exe in (
                (os.environ.get('CC', 'cc'), 'c11', 'relations.c', client),
                (os.environ.get('CXX', 'c++'), 'c++17', 'consumer.cc', consumer)):
            subprocess.run([program, '-std='+standard, '-Wall', '-Wextra', '-Werror',
                            '-Wno-deprecated-declarations', '-DTEST_TILE_BACKGROUND', '-fPIC', '-O2', '-I', prefix/'include',
                            Path(__file__).with_name(source), '-L', prefix/'lib',
                            '-lheif', '-ldl', '-o', exe], check=True)
        for codec in SAMPLES:
            for case in (*DEPTH, 'grid', 'rotate', 'mirror', 'crop', 'alpha', 'alpha-crop', 'alpha-portrait', 'alpha-nested'):
                path = Path(folder)/f'{case}.{codec}'
                path.write_bytes(fixture(codec, case))
                a, b = (run(client, lib, path) for lib in libraries)
                require(a == b, f'{path.name}: observations differ\n{a}\n{b}')
                cpp, other = (run(consumer, lib, path) for lib in libraries)
                require(cpp == other and ' main ' in cpp and 'decode=' not in cpp,
                        f'{path.name}: C++ observations differ or decode failed\n{cpp}\n{other}')
                lines = dict(s.split(',', 1) for s in a.splitlines())
                thumbnails, auxiliary, depth, tiles = (lines[k] for k in (
                    'thumbnails', 'auxiliary', 'depth', 'grid'))
                if case in DEPTH:
                    require(thumbnails.startswith('2 ') and 'f6=1 5 ' in auxiliary
                            and APPLE[:-1].decode() in auxiliary and depth.count('info=1') == 2,
                            f'{path.name}: incomplete auxiliary results')
                    require('Apple=5 64x64/' in cpp and cpp.count('thumb=') == 2,
                            f'{path.name}: C++ did not decode the Apple gain map and thumbnails')
                    expected = 2
                elif case in ('alpha-crop', 'alpha-portrait', 'alpha-nested'):
                    require(auxiliary.startswith('1 ') and tiles.count('1x1 ') == 2,
                            f'{path.name}: expected two single-tile layouts')
                    expected = 2
                else:
                    require('v0 3x2 ' in tiles and ' 2 3 4 5 6 7 ' in tiles, 'missing tile IDs')
                    expected = 12
                tile = {'alpha-portrait': '188x124', 'alpha-nested': '120x64'}.get(case, '64x64')
                require(tiles.count(f' 0/0 {tile}/') == expected, f'{path.name}: missing tile output')
                background = lines.get('background', '').split()
                if auxiliary.startswith('0 '):
                    require(not background, f'{path.name}: unexpected background pass')
                else:
                    require(len(background) == 4 and background[1] == background[3]
                            and background[0] != background[2],
                            f'{path.name}: RGB should change, RGBA should be preserved')
                rows.append([codec, case, thumbnails.split()[0], auxiliary.split()[0],
                             depth.split()[0], expected, len(background), 'exact',
                             sha256((a+cpp).encode()).hexdigest()])
    output = args.work/'c-relation-cases.csv'
    golden = ROOT/'docs'/output.name
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        table = csv.writer(stream, lineterminator='\n')
        table.writerow('codec case thumbnails auxiliaries depth tile_decodes background_decodes result observation_sha256'.split())
        table.writerows(rows)
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), f'{output.name} changed')
    print(output.name, len(rows), 'matches,', sum(row[5] for row in rows), 'tile decodes and',
          sum(row[6] for row in rows), 'background checks per library')


if __name__ == '__main__':
    main()
