#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise additional libheif 1.23 clients against both providers."""
import argparse
import csv
import os
import struct
import subprocess
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from author import run
from compare import ROOT, require
from processing import save

CODECS = {1: 'HEIC', 4: 'AVIF'}
ANIMATIONS = {
    'HEIC': ('heic-public/data/heic.fyi/image-sequence.heics', 24),
    'AVIF': ('avif-iso/official/av1-avif/testFiles/Netflix/avis/Chimera-AV1-10bit-480x270.avif', 95),
}


def add_group(path):
    # Relocate meta without changing the absolute offsets of the media bytes.
    def box(tag, data):
        return struct.pack('>I4s', len(data) + 8, tag) + data

    data = bytearray(path.read_bytes())
    i = data.index(b'meta') - 4
    size = int.from_bytes(data[i:i+4], 'big')
    group = box(b'grpl', box(b'altr', struct.pack('>IIII', 0, 90, 1, 1)))
    meta = box(b'meta', data[i+8:i+size] + group)
    data[i+4:i+8] = b'free'
    path.write_bytes(data + meta)


def same(client, libs, *argv):
    values = [run(client, lib, *argv) for lib in libs]
    require(values[0] and all(v == values[0] for v in values), (client, argv, values))
    return values[0]


def extensions(args, tmp, writers):
    a = args.work / 'annotations'
    libs = list(writers.values())
    rows = []
    for codec, name in CODECS.items():
        for writer, lib in writers.items():
            for case in ['note', 'tag', 'ref', 'camera', 'mini', 'group']:
                path = tmp / f'{writer}-{codec}-{case}'
                run(a, lib, 'write', path, str(codec), 'camera' if case == 'group' else case)
                if case == 'group':
                    add_group(path)
                result = same(a, libs, 'read', path, str(codec), case)
                rows.append([name, case, writer, len(result.splitlines()), 'exact'])
    for exe, argv in [('components', ['test']), ('plugins', [tmp/'original-4-camera']),
                      ('wrappers', [tmp/'original-4-note'])]:
        result = same(args.work/exe, libs, *argv)
        rows.append(['-', exe, '-', len(result.splitlines()), 'exact'])
    save(args, 'extensions', ['codec', 'case', 'writer', 'lines', 'comparison'], rows)


def optional(args, tmp):
    # The standard pinned build disables both dynamic loading and unci.
    libs = {'rust': args.rust}
    if args.extra:
        libs['original-extra'] = args.extra
    fixture = args.work / 'fixtures'
    readers = list(libs.values())
    same(args.work/'plugins', readers, fixture/'codec.so', fixture)
    for path in [None, '', '/missing/a:/missing/b', ':/missing/a::/missing/b:']:
        with patch.dict(os.environ):
            if path is None:
                os.environ.pop('LIBHEIF_PLUGIN_PATH', None)
            else:
                os.environ['LIBHEIF_PLUGIN_PATH'] = path
            output = same(args.work/'plugins', readers, 'paths')
            expected = (path or '/usr/local/lib/libheif').removesuffix(':').split(':')
            require(output.decode().splitlines() == [f'path [{p}]' for p in expected], output)
    rows = [['dynamic-encoder', '-', '-', 'exact']]
    for mode in [0, 3, 4, 5]:
        for writer, lib in libs.items():
            path = tmp/'unci'
            run(args.work/'components', lib, 'write', path, str(mode))
            result = same(args.work/'components', readers, 'read', path)
            require(result.endswith(b'pixels 3072\n'), result)
            rows.append(['unci', mode, writer, 'exact'])
    if args.extra:
        save(args, 'optional', ['case', 'compression', 'writer', 'comparison'], rows)


def video(lines, n):
    frames = [line.split() for line in lines if line.startswith('frame ')]
    require(len(frames) == n and 'end=13' in lines, lines[-3:])
    require([int(f[1]) for f in frames] == list(range(n)), frames)
    return frames


def ffmpeg(path):
    # A lone '+' preserves the decoder's pixel format and disables automatic
    # conversions. FFmpeg 6 otherwise scales full-range yuvj420p to TV range
    # when yuv420p is requested, changing the samples before comparison.
    b = subprocess.check_output(['ffmpeg', '-v', 'error', '-threads', '1', '-i', path,
                                 '-map', '0:v:0', '-vsync', '0', '-pix_fmt', '+',
                                 '-f', 'rawvideo', '-'], timeout=45)
    size = 64 * 64 * 3 // 2
    require(len(b) == 3*size, len(b))
    return [sha256(b[i:i+size]).hexdigest() for i in range(0, len(b), size)]


def sequences(args, tmp, writers, *, static=None):
    client = args.work / 'sequence'
    providers = {name: (client, lib) for name, lib in writers.items()}
    if static:
        # dladdr must resolve the API to the executable itself for this client.
        providers['static'] = (static, static)

    def read_all(path):
        outputs = [run(exe, lib, 'read', path, '6') for exe, lib in providers.values()]
        if static:
            archived = outputs.pop()
            require(archived == outputs[1], f'static sequence reader mismatch: {path}')
        return [out.decode().splitlines() for out in outputs]

    rows = []
    report = 'sequences'
    for codec, name in CODECS.items():
        for writer, (exe, lib) in providers.items():
            for gop in ['lowdelay', 'intra']:
                path = tmp/'sequence'
                with patch.dict(os.environ, {'HEIF_TEST_INTRA': '1'} if gop == 'intra' else {}):
                    run(exe, lib, 'write', path, str(codec))
                outputs = read_all(path)
                a, b = [video(o, 6) for o in outputs]
                # Only the decoded pixel hashes can differ. Check the entire
                # transcript, including the raw samples, references, TAI and EOF.
                for x, y in zip(a, b, strict=True):
                    outputs[0][outputs[0].index(' '.join(x))] = ' '.join(x[:3] + [y[3]] + x[4:])
                require(outputs[0] == outputs[1], outputs)
                require([f[2] for f in b] == ['40', '41', '42']*2, b)
                require([f[4:] for f in b] == [[str(123456+i), 'visual'] for i in range(3)]*2, b)
                require(outputs[1][-1].count(' data=7.') == 6 and outputs[1][-1].endswith(' end=13'), outputs)
                pixels = [f[3] for f in b]
                require(pixels[:3] == pixels[3:], pixels)
                delta = [i for i in range(6) if a[i][3] != pixels[i]]
                if delta:
                    # The older distribution decoder produces different pixels
                    # on the second pass over this inter-predicted track.
                    version = run(client, args.original, 'de265-version', '-', '-').strip()
                    require(version == b'1.0.15' and codec == 1 and gop == 'lowdelay'
                            and writer == 'rust' and delta == [4, 5], (version, a, b))
                    report = 'sequences-1.0.15'
                    print('libde265 1.0.15 reference differs at frames', delta, flush=True)
                if codec == 1:
                    native = ffmpeg(path)
                    require(native == pixels[:3], (name, writer, gop, native, pixels[:3]))
                rows.append([name, writer, gop, 'repeat', 6, 6, 'exact', 6-len(delta),
                             '3/3' if codec == 1 else '-'])
                if gop == 'intra':
                    for mode, n in [('ONCE', 3), ('CAP', 4)]:
                        with patch.dict(os.environ, {'HEIF_TEST_'+mode: '1'}):
                            reference, result = read_all(path)
                        require(reference == result, (reference, result))
                        require(video(result, n) == b[:n], result)
                        packets = 4 if mode == 'CAP' else 6
                        require(result[-1].count(' data=7.') == packets, result)
                        rows.append([name, writer, gop, mode.lower(), n, packets, 'exact', n, '-'])
    header = 'codec writer gop case frames raw timing_metadata equal_pixels ffmpeg'.split()
    if static:
        # Keep the upstream two-writer golden file stable. Check the third
        # writer against every Rust case, including partial playback.
        def records(writer):
            return [row[:1] + row[2:] for row in rows if row[1] == writer]
        require(records('static') == records('rust'), 'static sequence writer mismatch')
        with (args.work/'c-static-sequences.csv').open('w', newline='') as stream:
            out = csv.writer(stream, lineterminator='\n')
            out.writerow(header)
            out.writerows(row for row in rows if row[1] == 'static')
        rows = [row for row in rows if row[1] != 'static']
    save(args, report, header, rows)


def public(args, *, static=None):
    rows = []
    for codec, (relpath, n) in ANIMATIONS.items():
        path = ROOT/'target'/relpath
        result = same(args.work/'sequence', [args.original, args.rust], 'read', path, str(n))
        if static:
            require(run(static, static, 'read', path, str(n)) == result,
                    f'static animation transcript mismatch: {path}')
        lines = result.decode().splitlines()
        for _, index, duration, digest, *_ in video(lines, n):
            rows.append([codec, path.name, lines[1].split()[4], lines[2].split('=')[1],
                         index, duration, digest, 'exact'])
    save(args, 'sequences-public', 'codec file timescale repetitions frame duration yuv_sha256 comparison'.split(), rows)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    for key in ['work', 'original', 'rust', 'extra']:
        p.add_argument('--'+key, type=Path, required=key != 'extra')
    p.add_argument('--check', action='store_true')
    p.add_argument('--public', action='store_true')
    args = p.parse_args()
    for key in ['HEIF_TEST_INTRA', 'HEIF_TEST_ONCE', 'HEIF_TEST_CAP']:
        os.environ.pop(key, None)
    with TemporaryDirectory(dir=args.work) as directory:
        writers = {'original': args.original, 'rust': args.rust}
        extensions(args, Path(directory), writers)
        optional(args, Path(directory))
        sequences(args, Path(directory), writers)
    if args.public:
        public(args)
