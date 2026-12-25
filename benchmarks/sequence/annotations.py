#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read each annotated file with both implementations and an independent oracle."""
import argparse
import csv
import io
from itertools import product
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from interop import ROOT, require, run

BASELINE = ROOT / 'docs/annotations.csv'
CLOCK = '4294967297 999 -17 2'
SOURCE = [bytes((i * 31 + i // 64 * 7 + n * 11) % 256 for i in range(6144)) for n in range(4)]
TOOLS = ('rust', 'reference')


def stamp(n):
    return f'{10**19 + n} {4*(n & 1) + (n & 2) + (n >> 2)}'


def expected(mode, components):
    if mode not in range(3, 7):
        ids = 'component Y\ncomponent \ncomponent Cr\n' if components else ''
        return (f'{CLOCK} {stamp(5)} image-17 {mode}\n{ids}'
                'zh-Hans 全景图\nen Panorama\n').encode() + SOURCE[0]
    lines = []
    for k, name in enumerate(('visual', 'events')):
        lines.append(f'{name} {CLOCK}\n')
        for i in range(4):
            tai = stamp(4*k+i) if mode % 2 or i in (0, 2) else '-'
            content = name + '-' + 'x'*(i+1) if mode % 2 or i in (1, 2) else ''
            lines.append(f'{tai} {content}\n')
    return ''.join(lines).encode()


def boxes(data, kind):
    pos = 0
    while pos < len(data):
        length, tag = struct.unpack_from('>I4s', data, pos)
        require(8 <= length <= len(data)-pos, 'box extent')
        if tag == kind:
            yield data[pos+8:pos+length]
        pos += length


def layout(data, interleaved):
    for kind in (b'moov', b'trak', b'mdia', b'minf', b'stbl'):
        data = [b for item in data for b in boxes(item, kind)]
    require(len(data) == 2, 'track count')
    for table in data:
        info = list(boxes(table, b'saio'))
        require(len(info) == 2, 'aux info stream count')
        counts = [struct.unpack_from('>I', item, 12)[0] for item in info]
        require(counts == ([4, 4] if interleaved else [1, 1]), f'saio {counts}')
        if not interleaved:
            continue
        offsets = {item[4:8]: struct.unpack_from('>4I', item, 16) for item in info}
        media = struct.unpack_from('>4I', next(boxes(table, b'stco')), 8)
        for sizes in boxes(table, b'saiz'):
            kind, fixed = sizes[4:8], sizes[12]
            lengths = [fixed]*4 if fixed else sizes[17:]
            following = offsets[b'suid'] if kind == b'stai' else media
            for pos, length, end in zip(offsets[kind], lengths, following, strict=True):
                if length:
                    require(pos+length == end, 'non-adjacent packet')


def compare(work, path, codec, writer, mode, route):
    movie = mode in range(3, 7)
    args = codec, path, 8, mode, route
    run(work/writer, 'annotations-write', *args, data=b''.join(SOURCE) if movie else SOURCE[0])
    want = expected(mode, route == 'components')
    for reader in TOOLS:
        actual = run(work/reader, 'annotations-read', *args).stdout
        require(actual == want, f'{args} {writer} to {reader} annotation or still pixels {actual[:100]!r}')
    if movie:
        interleaved = writer == 'rust' and mode >= 5
        layout([path.read_bytes()], interleaved)
        native = b'64 64 1000 1000 1\n' + b''.join(
            struct.pack('<I', i+20)+frame for i, frame in enumerate(SOURCE))
        raw = []
        for reader in TOOLS:
            decoded = run(work/reader, 'tracks-decode', codec, path, 8, 1, 1).stdout
            require(decoded == native, f'{args} {reader} frame duration or native pixels')
            raw.append(run(work/reader, 'tracks-read', codec, path, 8).stdout)
        require(raw[0] == raw[1], 'raw media or metadata samples')
        require(f"r 2 {int.from_bytes(b'cdsc', 'big')} 1\n".encode() in raw[0], 'cdsc reference')
        for i in range(4):
            require(f's 2 {20+i} 3\n'.encode()+bytes([i, 255, 0]) in raw[0], 'URI sample')
        count = 8 if mode % 2 else 4
        return [codec, writer, 'sequence', 'dense' if mode % 2 else 'sparse',
                'interleaved' if mode >= 5 else 'contiguous',
                'interleaved' if interleaved else 'contiguous',
                '-', 0, 0, 2, 8, count, count, 4, 'same', 'same', 'same']
    return [codec, writer, 'still', route, '-', '-', mode, 2, 3 if route == 'components' else 0,
            0, 0, 1, 1, 1, 'same', 'same', 'same']


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    parser.add_argument('--components', type=Path, help='second work directory with WITH_UNCOMPRESSED_CODEC=ON')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow(('codec writer kind variant requested layout projection texts components tracks '
                    'samples timestamps nonempty_ids frames rust libheif native_pixels').split())
    with TemporaryDirectory(dir=args.work) as folder:
        for codec, writer in product(('heic', 'avif'), TOOLS):
            path = Path(folder)/f'test.{codec}'
            for mode in (255, 0, 1, 31, 3, 4, 5, 6):
                table.writerow(compare(args.work, path, codec, writer, mode, 'standard'))
            if writer == 'reference':
                for mode in (0, 1):
                    table.writerow(compare(args.work, path, codec, writer, mode, 'handle'))
            if args.components:
                table.writerow(compare(args.components, path, codec, writer, 1, 'components'))
            print(codec, writer, 'OK', flush=True)
    data = buf.getvalue().encode()
    if args.check:
        baseline = BASELINE.read_bytes().splitlines(keepends=True)
        require(data == b''.join(row for row in baseline if args.components or row.split(b',')[3] != b'components'),
                'annotation comparison changed')
    (args.work / BASELINE.name).write_bytes(data)
    print(len(data.splitlines())-1, 'files checked with both readers')


if __name__ == '__main__':
    main()
