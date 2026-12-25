#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P10.25. Compare mask samples, MIME annotations and packet-preserving edits."""

import argparse
import csv
import io
from itertools import product
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import zlib

from annotations import SOURCE, TOOLS, expected, layout
from interop import ROOT, require, run

CODECS = ('heic', 'avif')
KINDS = ('coded', 'iden', 'grid', 'iden-grid', 'iovl')
CAPTION = ('风景 · short caption\n' * 1000).encode()


def mask(work, folder, codec, source, bits, mode):
    path = folder / f'image.{codec}'
    tile = folder / f'tile.{source}'
    args = codec, path, bits, mode, 'mask'
    code = 'B' if bits == 8 else 'H'
    values = [(i * 17 + i // 64 * 3 + 7) % (1 << bits) for i in range(4096)]
    raw = struct.pack(f'<4096{code}', *values)
    run(work / 'rust', 'update-source', source, tile, bits, mode, 'mask', data=raw)
    run(work / 'rust', 'update-source', codec, path, 8, 0, 'base', data=SOURCE[0][:4096])
    run(work / 'rust', 'update-write', *args, data=tile.read_bytes())
    grid = [values[i : i + 64] * (2 if mode in (2, 3) else 1) for i in range(0, 4096, 64)]
    if mode in (1, 3):
        grid = list(zip(*grid))[::-1]
    w, h = len(grid[0]), len(grid)
    want = struct.pack(f'<{w * h}{code}', *(v for row in grid for v in row))
    header = f'{w} {h} {bits}\n'.encode()
    api = 'mask'
    for reader in TOOLS:
        actual = run(work / reader, 'update-read', *args).stdout
        if reader == 'reference' and actual.startswith(b'rgb '):
            require(mode == 4 and actual == b'rgb ' + header + want * 3, 'overlay planes')
            api = 'native-rgb'
        else:
            require(actual == header + want, f'{reader} {args} {source}: {actual[:25]!r}')
    return [codec, 'mask', source, KINDS[mode], bits, w * h, 'exact', api, '-']


def inline(work, folder, codec, wide):
    path = folder / f'inline.{codec}'
    args = codec, path, 8, wide, 'inline'
    run(work / 'rust', 'update-source', codec, path, 8, 0, 'base', data=SOURCE[0][:4096])
    data = bytes([0x83, 0x7E, 0xAA, 0x07]) * 131
    run(work / 'rust', 'update-write', *args, data=data)
    actual = run(work / 'rust', 'update-read', *args).stdout
    want = bytes(255 if data[i // 8] & (128 >> (i % 8)) else 0 for i in range(127 * 33))
    require(actual == b'127 33 8\n' + want, 'inline pixels')
    file = path.read_bytes()
    width = 'I' if wide else 'H'
    prefix = bytes([0, wide]) + struct.pack(
        '>' + width * 2 + 'BB' + width.lower() * 2 + width * 2 + 'B',
        70000 if wide else 64,
        64,
        1,
        5,
        1,
        -2,
        127,
        33,
        1,
    )
    start = file.index(prefix) + len(prefix)
    size = struct.unpack_from('>I', file, start)[0]
    packed = file[start + 4 : start + 4 + size]
    d = zlib.decompressobj(-15)
    require(d.decompress(packed) == data and d.eof and not d.unused_data, 'deflate bytes')
    require(run(work / 'reference', 'update-read', *args).stdout == b'empty region', 'upstream method')
    return [
        codec,
        'inline',
        'rust',
        'deflate-wide' if wide else 'deflate',
        1,
        len(want),
        'exact',
        'empty-region',
        'zlib',
    ]


def text(work, extra, folder, codec, writer, method):
    path = folder / f'text.{codec}'
    args = codec, path, 8, 0, method
    if writer == 'rust':
        run(work / 'rust', 'update-source', codec, path, 8, 0, 'base', data=SOURCE[0][:4096])
        run(work / 'rust', 'update-write', *args, data=CAPTION)
    else:
        run(extra / 'reference', 'update-text', *args, data=SOURCE[0] + CAPTION)
    require(run(work / 'rust', 'update-read', *args).stdout == CAPTION, 'Rust text')
    require(run(extra / 'reference', 'update-read', *args).stdout == CAPTION, 'enabled text')
    std = run(work / 'reference', 'update-read', *args).stdout
    require(std in (CAPTION, b'unsupported encoding'), 'standard text')
    return [
        codec,
        'text',
        writer,
        method,
        8,
        len(CAPTION),
        'exact',
        'exact' if std == CAPTION else 'disabled',
        'enabled-exact',
    ]


def movie(work, extra, folder, codec, writer, mode, cover):
    path = folder / f'update.{codec}'
    args = codec, path, 8, mode, 'cover' if cover else 'sequence'
    run(work / writer, 'annotations-write', *args, data=(SOURCE[0] if cover else b'') + b''.join(SOURCE))
    original = run(work / 'reference', 'tracks-read', codec, path, 8).stdout
    run(work / 'rust', 'update-movie', *args)
    file = path.read_bytes()
    layout([file], False)
    require(b'obsolete-caption' not in file, 'old caption')
    lines = expected(mode, False).decode().splitlines()
    lines[0] = lines[0].replace('visual ', 'visual-revised ').replace(' 999 ', ' 1234 ')
    lines[2] = lines[2].rsplit(' ', 1)[0] + ' replacement'
    lines[3] = lines[3].replace(str(10**19 + 2), '9001')
    want = ('\n'.join(lines) + '\n').encode()
    native = b'64 64 1000 1000 1\n' + b''.join(
        struct.pack('<I', i + 20) + frame for i, frame in enumerate(SOURCE)
    )
    for reader in TOOLS:
        actual = run(work / reader, 'annotations-read', *args).stdout
        require(actual == want, f'{reader} annotations {actual!r}')
        raw = run(work / reader, 'tracks-read', codec, path, 8).stdout
        require(raw == original, 'raw packets, references or timing')
        require(run(work / reader, 'tracks-decode', codec, path, 8, 1, 1).stdout == native, 'frames')
    if cover:
        for binary in (work / 'rust', extra / 'reference'):
            require(
                run(binary, 'update-read', codec, path, 8, 0, 'compress_zlib').stdout
                == '动画封面'.encode(),
                'cover text',
            )
    return [
        codec,
        'movie-cover' if cover else 'movie',
        writer,
        mode,
        8,
        8,
        'exact',
        'exact',
        'pixels-exact',
    ]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument(
        '--extra', type=Path, required=True, help='worker with zlib and Brotli enabled in libheif'
    )
    ap.add_argument('--check', action='store_true')
    opts = ap.parse_args()
    work = opts.work
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow('codec case source variant bits units rust libheif additional'.split())
    with TemporaryDirectory(dir=work) as folder:
        cases = [
            (inline, (work,), product(CODECS, range(2))),
            (
                text,
                (work, opts.extra),
                product(CODECS, TOOLS, ('identity', 'deflate', 'compress_zlib', 'br')),
            ),
            (movie, (work, opts.extra), product(CODECS, TOOLS, range(3, 7), (False, True))),
            (mask, (work,), product(CODECS, CODECS, (8, 10, 12), range(len(KINDS)))),
        ]
        for fn, prefix, inputs in cases:
            for args in inputs:
                if fn == movie and args[-1] and args[1] != 'rust':
                    continue
                print(fn.__name__, *args, flush=True)
                table.writerow(fn(*prefix, Path(folder), *args))
    output = work / 'annotation-updates.csv'
    output.write_bytes(buf.getvalue().encode())
    if opts.check:
        require(
            output.read_bytes() == (ROOT / 'docs' / output.name).read_bytes(), 'annotation results changed'
        )


if __name__ == '__main__':
    main()
