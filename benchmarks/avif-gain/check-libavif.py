#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read synthetic output and pinned AOMedia vectors through libavif's own API."""
import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
from tempfile import TemporaryDirectory

from run import DEFAULT, check, digest, synthetic, write

HERE = Path(__file__).resolve().parent
TARBALL = 'c6b112db24b7df758b9cdfee53c96a38c528d5023dc8064b91be4ed4ce7a9e0a'


def pkg(flag):
    return subprocess.check_output(['pkg-config', flag, 'dav1d'], text=True).strip()


def build(tmp, archive, rev, *, strict_fp=False):
    if archive is None:
        archive = tmp/'libavif.tar.gz'
        subprocess.run(['curl', '-fsSL', '--proto', '=https', '--proto-redir', '=https',
                        '--max-time', '120', '--retry', '3', '--max-filesize', '33554432',
                        'https://codeload.github.com/AOMediaCodec/libavif/tar.gz/'+rev,
                        '-o', archive], check=True)
    check(digest(archive) == TARBALL, 'libavif source checksum mismatch')
    check(pkg('--modversion') == '1.5.1', 'expected dav1d 1.5.1')
    src, obj, reader = tmp/'source', tmp/'build', tmp/'read-libavif'
    src.mkdir()
    subprocess.run(['tar', 'xzf', archive, '--strip-components=1', '-C', src], check=True)
    # Reproduce separate multiply/add rounding on platforms with FMA.
    fp = ['-DCMAKE_C_FLAGS=-ffp-contract=off'] if strict_fp else []
    subprocess.run(['cmake', '-S', src, '-B', obj, '-DCMAKE_BUILD_TYPE=Release', *fp,
                    '-DBUILD_SHARED_LIBS=OFF', '-DAVIF_LIBYUV=OFF', '-DAVIF_CODEC_AOM=OFF',
                    '-DAVIF_CODEC_DAV1D=SYSTEM', '-DAVIF_BUILD_APPS=OFF', '-DAVIF_BUILD_TESTS=OFF',
                    '-DDAV1D_LIBRARY='+pkg('--variable=libdir')+'/libdav1d.so',
                    '-DDAV1D_INCLUDE_DIR='+pkg('--variable=includedir')], check=True)
    subprocess.run(['cmake', '--build', obj, '--parallel', '2'], check=True)
    subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-I', src/'include',
                    HERE/'read-libavif.c', obj/'libavif.a', *shlex.split(pkg('--libs')),
                    '-lm', '-pthread', '-o', reader], check=True)
    return src, reader


def exercise(work, tmp, archive):
    official = json.loads((HERE/'official.json').read_text())['libavif']
    src, reader = build(tmp, archive, official['rev'])
    rows = []
    def verify(writer, name, path, expected, *args):
        p = subprocess.run([reader, path, *map(str, args)], text=True, capture_output=True, timeout=30)
        result = p.stdout.strip()
        if p.returncode == 1 and p.stderr.startswith('Invalid tone mapped image item'):
            result = 'rejected-tmap'
        check(result == expected and p.returncode == int(result == 'rejected-tmap'),
              f'{writer} {name} {result} {p.stderr}')
        rows.append(dict(writer=writer, case=name, result=result))

    data = synthetic()
    n = 512*384*3
    raw, file = tmp/'S', tmp/'S.avif'
    for channels in (1, 3):
        raw.write_bytes(data if channels == 3 else data[:n]+data[n::3])
        for mode, transfer in [('file', 13), ('single', 13), ('pq', 16), ('hlg', 18)]:
            for writer in (['rust', 'original'] if mode == 'file' else ['rust']):
                with raw.open('rb') as f, file.open('wb') as out:
                    subprocess.run([work/'bin'/('encode-'+writer), '1', '512', '384',
                                    str(channels), '90', mode], stdin=f, stdout=out, check=True)
                # The libheif generic item writer lacks a preferred altr group.
                label = ('grid' if mode == 'file' else mode) + ('-Y8' if channels == 1 else '-RGB8')
                verify(writer, label, file, 'rendered' if writer == 'rust' else 'base-only',
                       transfer, channels if writer == 'rust' else 0)

    exceptions = {
        'seine_hdr_gainmap_wrongaltr': 'base-only',
        'seine_sdr_gainmap_notmapbrand': 'base-only',
        'unsupported_gainmap_minimum_version': 'base-only',
        'unsupported_gainmap_version': 'base-only',
        'seine_sdr_gainmap_gammazero': 'rejected-tmap',
        'supported_gainmap_writer_version_with_extra_bytes': 'rejected-tmap',
        'seine_sdr_gainmap_srgb_icc': 'map-without-icc-render',
    }
    for name, sha in official['samples'].items():
        path = src/name
        check(digest(path) == sha, 'libavif sample mismatch')
        if b'tmap' in path.read_bytes():
            verify('libavif', path.name, path, exceptions.get(path.stem, 'rendered'))
    check(len(rows) == 25, 'expected 10 generated files and 15 official candidates')
    return rows


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=DEFAULT)
    ap.add_argument('--archive', type=Path, help='use the pinned libavif source archive offline')
    ap.add_argument('--output', type=Path, required=True)
    args = ap.parse_args()
    os.umask(0o077)
    with TemporaryDirectory(dir=args.work) as tmp:
        write(args.output, exercise(args.work, Path(tmp), args.archive))
