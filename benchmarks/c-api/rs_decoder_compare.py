#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare an extracted Linux SDK with native.sh reference on the public corpora."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
import os
from pathlib import Path
import platform
import re
import shlex
import subprocess
from tempfile import TemporaryDirectory

import compare
import extended
import p201_linkage
from author import run
from compare import LIB, TARGET, require


def check_decoder(args, library, expected):
    # Match the search order of compare.read and author.run. Both decoders
    # report ABI version 1.1.3, so checking the version alone is insufficient.
    search = os.pathsep.join(filter(None, [str(library.parent), os.getenv('LD_LIBRARY_PATH')]))
    listing = subprocess.check_output(['ldd', args.work/'client'], text=True,
                                      env=dict(os.environ, LD_LIBRARY_PATH=search, LD_BIND_NOW='1'))
    match = re.search(r'^\s*libde265\.so\.0 => (.+) \(0x[0-9a-f]+\)$', listing, re.M)
    require(match and Path(match[1]).samefile(expected), f'expected {expected}\n{listing}')
    require(run(args.work/'sequence', library, 'de265-version', '-', '-').strip() == b'1.1.3',
            f'wrong decoder ABI for {library}')
    print('libde265.so.0:', expected.resolve(), flush=True)


def static_clients(args, bundled, directory):
    # Build the same C sources against the relocated SDK's pkg-config
    # metadata. The client's inode check accepts only its own executable.
    lib = args.sdk.resolve()/'lib'
    env = dict(os.environ, PKG_CONFIG_PATH=str(lib/'pkgconfig'))
    flags = shlex.split(subprocess.check_output(
        ['pkg-config', '--cflags', '--libs', 'libheif-static'], text=True, env=env))
    require('-DLIBHEIF_STATIC_BUILD' in flags and
            any(Path(f).is_file() and Path(f).samefile(lib/'libheif.a') for f in flags if f.endswith('.a')),
            'expected the installed static archive')
    static = argparse.Namespace(**vars(args))
    static.work = directory
    for name in ('client', 'sequence'):
        exe = directory/name
        subprocess.run(['cc', '-O2', '-std=c11', '-Wno-deprecated-declarations',
                        Path(__file__).with_name(name+'.c'), *flags, '-lcrypto', '-o', exe], check=True)
        search = os.pathsep.join(filter(None, [str(directory), os.getenv('LD_LIBRARY_PATH')]))
        p201_linkage.linked(exe, True, args.rust, bundled,
                            dict(os.environ, LD_LIBRARY_PATH=search, LD_BIND_NOW='1'))
    require(run(directory/'sequence', directory/'sequence', 'de265-version', '-', '-').strip() == b'1.1.3',
            'wrong static decoder ABI')
    compare.run(static, directory/'client', 'static')
    require((directory/'static.csv').read_bytes() == (args.work/'rust.csv').read_bytes(),
            'static and shared public decode reports differ')


def static_report(args):
    files = [args.rust, args.rust.with_name('libheif.a'), args.sdk/'libde265-rs/lib/libde265.so.0']
    files += [args.work/(r+'.csv') for r in ('rust', 'c-heic-wide', 'c-sequences-public')]
    commit = (args.sdk/'COMMIT').read_text().strip()
    require(re.fullmatch('[a-f0-9]{40}', commit), 'missing SDK commit')
    synthetic = sha256((args.work/'c-static-sequences.csv').read_bytes()).hexdigest() if args.synthetic else ''
    with (args.work/'sdk-linkage.csv').open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(['arch', 'commit', 'shared_sha256', 'static_sha256', 'decoder_sha256',
                         'public_sha256', 'wide_sha256', 'frames_sha256', 'static_sequences_sha256'])
        values = [sha256(f.read_bytes()).hexdigest() for f in files]
        writer.writerow([platform.machine(), commit, *values, synthetic])
    print('Shared/static match: public decodes, high-depth planes and animation transcripts', flush=True)


def wide(args, *, static=None):
    with (args.work/'c-read.csv').open() as stream:
        bits = {(r['source'], r['path']): r['original_luma'] for r in csv.DictReader(stream)
                if r['set'] == 'HEIC' and r['original_luma'] in ('10', '12')}
    require(Counter(bits.values()) == {'10': 23, '12': 6}, 'high depth public files changed')
    rows = []
    for kind, source, name, path, _ in compare.cases(args):
        depth = bits.get((source, name))
        if kind != 'HEIC' or not depth:
            continue
        for fmt, storage in [('native', 16), ('rgba-le', 64), ('rgba-be', 64)]:
            data = extended.same(args.work/'client', [args.original, args.rust], path, 'borrow', fmt)
            if static:
                require(run(static, static, path, 'borrow', fmt) == data, (path, fmt, 'static'))
            record = data.decode().strip()
            require(',ok,' in record and f':{storage}/{depth}:' in record, (path, fmt, record))
            rows.append([source, name, depth, fmt, record])
    require(len(rows) == 87, 'incomplete high depth checks')
    with (args.work/'c-heic-wide.csv').open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(['source', 'path', 'bits', 'format', 'matched_record'])
        writer.writerows(rows)
    print('HEIC high depth', len(rows), 'matched', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', type=Path, required=True, help='extracted libheif-rs SDK root')
    parser.add_argument('--prefix', type=Path, default=LIB/'install', help='original libheif prefix')
    parser.add_argument('--de265', type=Path, default=TARGET/'c-api/de265', help='original libde265 prefix')
    parser.add_argument('--work', type=Path, default=TARGET/'rs-decoder-compare')
    parser.add_argument('--synthetic', action='store_true', help='also run synthetic sequences with FFmpeg')
    parser.add_argument('--static', action='store_true', help='also link and check the installed libheif.a')
    parser.set_defaults(check=True, heic=TARGET/'heic-public/data', avif=TARGET/'avif-iso/official')
    args = parser.parse_args()
    args.work = args.work.resolve()
    args.work.mkdir(parents=True, exist_ok=True)
    args.rust = args.sdk.resolve()/'lib/libheif.so.1'
    original = args.de265.resolve()/'lib/libde265.so.0'
    bundled = args.sdk.resolve()/'libde265-rs/lib/libde265.so.0'
    require(not original.samefile(bundled), 'expected two distinct decoders')
    for key in ('HEIF_TEST_INTRA', 'HEIF_TEST_ONCE', 'HEIF_TEST_CAP'):
        os.environ.pop(key, None)
    for name in ('client', 'sequence'):
        subprocess.run(['cc', '-O2', '-std=c11', '-Wno-deprecated-declarations',
                        '-I', args.prefix/'include', '-L', args.prefix/'lib',
                        f'-Wl,-rpath-link,{original.parent}', Path(__file__).with_name(name+'.c'),
                        '-lheif', '-lcrypto', '-ldl', '-o', args.work/name], check=True)
    # Only the original provider sees the upstream decoder in LD_LIBRARY_PATH.
    # The extracted SDK must find its private decoder by RUNPATH.
    with TemporaryDirectory(dir=args.work) as directory:
        temp = Path(directory)
        args.original = temp/'libheif.so.1'
        args.original.symlink_to(args.prefix.resolve()/'lib/libheif.so.1')
        (temp/'libde265.so.0').symlink_to(original)
        check_decoder(args, args.original, original)
        check_decoder(args, args.rust, bundled)
        compare.run(args, args.original, 'original')
        compare.run(args, args.rust, 'rust')
        compare.compare(args)
        static = temp/'static'
        if args.static:
            static.mkdir()
            static_clients(args, bundled, static)
        player = static/'sequence' if args.static else None
        extended.public(args, static=player)
        wide(args, static=static/'client' if args.static else None)
        if args.synthetic:
            extended.sequences(args, temp, {'original': args.original, 'rust': args.rust}, static=player)
        if args.static:
            static_report(args)


if __name__ == '__main__':
    main()
