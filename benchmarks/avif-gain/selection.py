#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check explicit AV1 picture choices separately from default primary decoding."""
import argparse
import csv
from hashlib import sha256
import json
from pathlib import Path
import runpy
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory

import official
from run import DEFAULT, check, digest, write

HERE = Path(__file__).resolve().parent
REFERENCE = official.SELECTION_REFERENCE
QUEBEC = ('av1-avif', 'testFiles/Xiph/quebec_3layer_op2.avif')
APPLE = ('av1-avif', 'testFiles/Apple/edge_case_testing/non_compliant/truncated_elementary_stream.avif')
CHIMERA = ('libavif', 'android_jni/avifandroidjni/src/androidTest/assets/animated_avif/'
           'Chimera-AV1-10bit-480x270.avif')
GRID = ('libavif', 'tests/data/color_grid_alpha_grid_tile_shared_in_dimg.avif')
SHARED = ('libavif', 'tests/data/color_grid_alpha_grid_shared_tiles.avif')


def build(tmp, archive, rev):
    shared = runpy.run_path(str(HERE/'check-libavif.py'))
    source, _ = shared['build'](tmp, archive, rev)
    reader = tmp/'selection-libavif'
    subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-O2', '-I', source/'include',
                    HERE/'selection-libavif.c', tmp/'build/libavif.a',
                    *shlex.split(shared['pkg']('--libs')), '-lm', '-pthread', '-o', reader],
                   check=True)
    return reader


def yuv(output, size, frames=None):
    header, pixels = output.split(b'\n', 1)
    w, h, bits = size
    check(tuple(map(int, header.split())) == (*size, 1) + (() if frames is None else (frames,)),
          f'unexpected YUV420 output: {header!r}')
    check(len(pixels) == (w*h + 2*((w+1)//2)*((h+1)//2)) * (1 if bits == 8 else 2),
          'incomplete YUV420 planes')
    return pixels


def exercise(data, work, reader, manifest):
    rust, original = [work/'bin'/('official-'+name) for name in ('rust', 'original')]
    rows = []

    def verified(case):
        repo, name = case
        path = data/repo/name
        check(digest(path) == manifest[repo]['samples'][name], 'sample digest: '+name)
        return path

    def libavif(path, source, error=None):
        p = subprocess.run([reader, source, path], capture_output=True, timeout=60)
        if error:
            check(p.returncode == 1 and not p.stdout and error in p.stderr,
                  f'expected {error!r} for {path.name}: {p.stderr!r}')
        else:
            check(p.returncode == 0, f'libavif {path.name}: {p.stderr!r}')
        return p.stdout

    def planes(path, *args, error=None):
        p = official.invoke([rust, '--yuv', *map(str, args)], path)
        if error:
            check(p.returncode == 1 and not p.stdout and error in p.stderr,
                  f'expected {error!r} for {args}: {p.stderr!r}')
        else:
            check(p.returncode == 0, f'Rust {path.name}/{args}: {p.stderr!r}')
        return p.stdout

    def compare(case, entry, item, size, point, reference, source, frames=1):
        path = verified(case)
        if reference == 'libheif':
            p = official.invoke([original, '--item-yuv', str(item)], path)
            check(p.returncode == 0, f'libheif: {p.stderr!r}')
            expected = yuv(p.stdout, size)
        else:
            mode = 'track' if source == 'track-first' else source
            expected = yuv(libavif(path, mode), size, frames)
        # Test the ordinary item or primary API as well as explicit layer selection.
        if entry == 'item':
            check(yuv(planes(path, 'item', item), size) == expected, f'{case} item {item} pixels')
        for threads in (1, 4):
            check(yuv(planes(path, 'point', item, point, threads), size) == expected,
                  f'{case} point {point}, {threads} threads')
            if entry == 'primary':
                check(yuv(planes(path, 'primary', threads), size) == expected, 'primary pixels')
        rows.append(dict(repository=case[0], path=case[1], entry=entry,
                         item=item, operating_point=point, width=size[0], height=size[1],
                         bits=size[2], sampling='420', reference=reference, source=source,
                         reference_frames=frames, threads_1_4_equal=True,
                         yuv_sha256=sha256(expected).hexdigest()))

    for case in (QUEBEC, APPLE, CHIMERA, GRID):
        path = verified(case)
        a, b = (official.read(worker, path, 'primary') for worker in (original, rust))
        check(official.classify(a, b) == ('only-rust' if case == QUEBEC else 'rejected-both'),
              f'unexpected default selection for {case}')
    compare(QUEBEC, 'primary', 1, (360, 182, 8), 2, 'libavif', 'primary')
    planes(verified(QUEBEC), 'point', 1, 0, 1, error=b'conflicting AV1 operating point')
    compare(APPLE, 'point', 1, (1024, 768, 8), 1, 'libavif', 'primary')
    planes(verified(APPLE), 'item', 1, error=b'AV1 picture layout')
    compare(APPLE, 'item', 2, (2048, 1536, 8), 0, 'libheif', 'item')
    libavif(verified(CHIMERA), 'primary', b'Primary item not specified')
    compare(CHIMERA, 'item', 1, (480, 270, 10), 0, 'libavif', 'track-first', 95)
    planes(verified(CHIMERA), 'item', 2, error=b'missing image item')
    libavif(verified(GRID), 'primary', b'av1C property of tile item ID 10')
    check('mixed grid formats' in official.read(rust, verified(GRID), 'primary')[2],
          'expected mixed grid rejection')
    check(official.classify(*(official.read(w, verified(SHARED), 'primary')
                              for w in (original, rust))) == 'same', 'valid shared tiles')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--archive', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    check(sys.byteorder == 'little', 'little-endian host required')
    check(args.output.resolve() != REFERENCE.resolve(), 'choose a separate output file')
    manifest = json.loads(official.MANIFEST.read_text())
    with TemporaryDirectory() as tmp:
        reader = build(Path(tmp), args.archive, manifest['libavif']['rev'])
        rows = exercise(args.data, args.work, reader, manifest)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    write(args.output, rows)
    if args.check:
        with REFERENCE.open(newline='') as a, args.output.open(newline='') as b:
            check(list(csv.DictReader(a)) == list(csv.DictReader(b)), 'selection results changed')
    print('Four native YUV comparisons and all negative and shared-tile controls passed')


if __name__ == '__main__':
    main()
