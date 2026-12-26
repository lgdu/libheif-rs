#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read unci/uncv files with libheif 1.23.7 and verify native components."""

import argparse
from hashlib import sha256
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from interop import ROOT, require
from profiles import save


def suites(work, check):
    rows = []
    files = sorted((work / 'results').glob('uncompressed_*.xml'))
    require(len(files) == 32, 'incomplete upstream tests')
    for file in files:
        suite = ElementTree.parse(file).find('testsuite')
        require(suite is not None and suite.get('name') == file.stem, file.name)
        for field in ('skipped', 'failures', 'errors'):
            require(suite.get(field) == '0', file.name + ' ' + field)
        for t in suite.findall('testcase'):
            require(t.get('status') == 'run', file.name)
            rows.append((file.stem, t.get('name'), 'passed'))
    require(len(set(rows)) == len(rows) == 181, 'upstream case count')
    save(work, 'uncompressed-upstream', 'suite case libheif_1_23_7', sorted(rows), check)


def frames(data):
    pos = 0
    while pos < len(data):
        w, h, dt, count = struct.unpack_from('<4I', data, pos)
        pos += 16
        require(w and h and 0 < count <= 256, 'invalid dimensions or components')
        planes = []
        for _ in range(count):
            kind, depth, fmt, pw, ph = struct.unpack_from('<5I', data, pos)
            pos += 20
            n = pw * ph * ((depth + 7) // 8)
            require(n and pos + n <= len(data), 'invalid plane size')
            planes.append((kind, depth, fmt, pw, ph, memoryview(data)[pos : pos + n]))
            pos += n
        yield w, h, dt, planes


def verify_components(name, planes):
    # Recreate the independent test pattern in uncompressed_encode_multicomponent.cc.
    if name == 'mixed_bpp_16_14.heif':
        require(len(planes) == 2, name)
        for i, (kind, depth, fmt, w, h, data) in enumerate(planes):
            require((kind, depth, fmt, w, h) == (0, 16 - 2 * i, 0, 8, 8), name)
            start = 100 * (i + 1)
            require(data == struct.pack('<64H', *range(start, start + 64)), name)
    if not name.startswith('multi_mono_'):
        return
    tag = name.removeprefix('multi_mono_').removesuffix('.heif')
    require(len(planes) == 4, name)
    types = {
        'uint8': (8, 0),
        'uint12': (12, 0),
        'uint16': (16, 0),
        'uint32': (32, 0),
        'int8': (8, 3),
        'int16': (16, 3),
        'int32': (32, 3),
        'float32': (32, 1),
        'float64': (64, 1),
        'complex32': (64, 2),
        'complex64': (128, 2),
    }
    for i, (kind, depth, fmt, w, h, data) in enumerate(planes, 1):
        require((kind, depth, fmt, w, h) == (0, *types[tag], 8, 8), name)
        expected = bytearray()
        for n in range(64):
            base = i * 37 + n + 1
            if fmt in (0, 3):
                value = base - 128 if tag == 'int8' else base
                expected.extend(value.to_bytes((depth + 7) // 8, 'little', signed=fmt == 3))
            else:
                code = '<f' if tag.endswith('32') else '<d'
                for scale in [0.1, 0.2] if fmt == 2 else [0.1]:
                    factor = struct.unpack(code, struct.pack(code, scale))[0]
                    expected.extend(struct.pack(code, base * factor))
        require(data == expected, name + ' input values')


def verify(name, pictures, movie, seeks):
    verify_components(name, pictures[0][3])
    ticks = [f[2] for f in pictures]
    once = name in ('movie-odd', 'movie-tiles')
    expected = [1] if once else [100, 250, 400] * 2
    require(ticks == (expected if movie else [0]), name + ' durations')
    require(
        seeks == (2 * len(pictures) if movie and name not in ('movie-rgb16', 'movie-rgba') else 0),
        name + ' seeks',
    )
    w, h, _, planes = pictures[0]
    if name == 'movie-odd':
        require((w, h) == (128, 129) and len(planes) == 3, name)
        require(planes[0][-1] == bytes((x + y) & 255 for y in range(h) for x in range(w)), name)
        for channel in planes[1:]:
            require(channel[3:5] == (64, 65) and channel[-1] == bytes([128]) * 4096 + bytes(64), name)
    if name == 'movie-tiles':
        require((w, h) == (4, 4) and len(planes) == 3, name)
        for i, channel in enumerate(planes):
            require(channel[-1] == bytes((i + 1) * 50 + j for j in range(16)), name)
    if name == 'movie-switch':
        require([f[0] for f in pictures] == [16, 24, 16] * 2, name)
    if movie and not once:
        require(pictures[:3] == pictures[3:], name + ' second pass')


def cross_read(work, directory):
    def run(binary, *args):
        result = subprocess.run(
            [work / ('uncompressed-' + binary), *args], cwd=directory, capture_output=True, timeout=120
        )
        if result.returncode:
            raise RuntimeError(f'{binary} {args} {result.stderr[-1200:]!r} {result.stdout[-1200:]!r}')
        return result.stdout

    def reference(file, movie):
        (directory / 'request').write_text(f'{int(movie)} {file}\n')
        run('reference', 'read uncompressed files')
        return (directory / 'decoded').read_bytes()

    run('worker', 'generate')
    rust = sorted(directory.iterdir())
    run('reference', 'generate uncompressed files')
    native = sorted(set(directory.iterdir()) - set(rust))
    tests = work / 'oracle/tests'
    data = ROOT / 'target/libheif-bench/libheif-1.23.7/tests/data'
    groups = [
        ('upstream-data', sorted([*data.glob('uncompressed_*.heif'), *data.glob('rgb_generic*.heif')]), 85),
        ('upstream-encode', sorted(tests.glob('encode_*.heif')), 26),
        (
            'upstream-components',
            sorted(
                p for p in (tests / 'libheif_test_output').glob('*.heif') if p.name != 'cpat_rggb.heif'
            ),
            17,
        ),
        ('libheif', native, 4),
        ('rust', rust, 50),
    ]
    # Unlike a round-trip of decoded pixels, these charts start with bytes
    # independently regenerated from uncompressed_encode.cc.
    differences = {f'encode_rrggbb_{depth}_be.heif' for depth in (9, 10, 12, 13)}
    inputs = []
    hashes = {}
    rows = []
    for source, files, count in groups:
        require(len(files) == count, f'{source} expected {count}, got {len(files)}')
        for path in files:
            name = path.name
            movie = name.startswith('movie-')
            buf = run('worker', 'movie' if movie else 'still', path)
            require(buf == reference(path, movie), name + ' native component mismatch')
            if not movie:
                require(
                    buf == reference(directory / 'repacked', False), name + ' repacked component mismatch'
                )
            if source == 'upstream-encode':
                expected = (directory / 'input-pixels').read_bytes()
                require(
                    expected == reference(directory / 'independent', False),
                    name + ' original decoder reading independent Rust encode',
                )
                require((expected != buf) == (name in differences), name + ' original encode changed')
                inputs.append(
                    (
                        name,
                        sha256(expected).hexdigest(),
                        sha256(buf).hexdigest(),
                        'exact' if expected == buf else 'different',
                        'exact',
                        'exact',
                    )
                )
            pictures = list(frames(buf))
            seeks = int((directory / 'seeks').read_text()) if movie else 0
            verify(name, pictures, movie, seeks)
            planes = pictures[0][3]
            plane_bytes = sum(len(plane[-1]) for frame in pictures for plane in frame[3])
            hashes[name] = sha256(buf).hexdigest()
            rows.append(
                (
                    source,
                    name,
                    'uncv' if movie else 'unci',
                    path.stat().st_size,
                    sha256(path.read_bytes()).hexdigest() if source == 'upstream-data' else '',
                    len(pictures),
                    sum(f[2] for f in pictures),
                    seeks,
                    len(planes),
                    '/'.join(str(p[1]) for p in planes),
                    plane_bytes,
                    hashes[name],
                    'exact',
                    '' if movie else 'exact',
                )
            )
    for prefix in ('movie-', 'still-'):
        for label in ('rgb', 'tiled', 'component', 'row', 'tile-component'):
            require(hashes[prefix + label] == hashes[prefix + 'ref'], prefix + label)
    for kind in ('rgb', 'rgba'):
        require(hashes['still-short-' + kind] == hashes['still-' + kind], 'uncC v1 ' + kind)
    return rows, inputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/uncompressed')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    suites(work, args.check)
    with TemporaryDirectory(dir=work) as tmp:
        rows, inputs = cross_read(work, Path(tmp))
    save(
        work,
        'uncompressed-inputs',
        'file input_sha256 libheif_output_sha256 libheif_encode_vs_input rust_encode_vs_input libheif_reads_rust',
        inputs,
        args.check,
    )
    save(
        work,
        'uncompressed-interop',
        'source file kind bytes source_sha256 pictures ticks rust_seeks components depth plane_bytes frames_sha256 native repacked',
        rows,
        args.check,
    )
    print(
        f'{len(rows)} files, {sum(r[5] for r in rows)} pictures, {sum(r[7] for r in rows)} seeks, {sum(r[10] for r in rows)} component bytes exact'
    )


if __name__ == '__main__':
    main()
