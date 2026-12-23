#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check packed RGB compositing on the little-endian libheif Linux reference build.

Run benchmarks/libheif/build.sh first. The driver links the same unmodified
objects as the reference, including the otherwise private RGB operator.
The public decode may instead flatten in the source colour space or skip
the operator. pipeline_equal compares AlphaImage.composite_libheif to the
public C API. rgb_operator_equal compares packed RGB against the original
planar RGB operator. public_decode_equal and public_diff_pixels show how
often that RGB-only calculation (using luma for mono sources) also matches
the complete public pipeline. public_same_as_none detects ignored backgrounds.
All files containing synthetic media are temporary.
"""

import argparse
import csv
from itertools import product
import json
import os
from pathlib import Path
import shlex
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

from run import DEPTHS, HERE, N, ROOT, SAMPLING, TARGET, equal, fixture, pack

BACKGROUNDS = ('default', 'solid', 'checker', 'zero')


def build_reference(prefix, output):
    # Use the pinned build's includes and definitions so private C++ class
    # layouts exactly match those of the linked objects. As in build_meter.py,
    # derive the full object list from CMake's compilation database.
    objects, flags = [], []
    for entry in json.loads((prefix.parent/'build/compile_commands.json').read_text()):
        command = shlex.split(entry['command'])
        obj = Path(entry['directory']) / command[command.index('-o') + 1]
        if 'heif.dir' in obj.parts:
            objects.append(obj)
            if entry['file'].endswith('/color-conversion/alpha.cc'):
                flags = [a for a in command if a.startswith(('-I', '-D', '-std='))]
    if not flags:
        raise ValueError('need the CMake build from benchmarks/libheif/build.sh')
    libs = shlex.split(subprocess.check_output(
        ['pkg-config', '--libs', 'x265', 'libde265', 'aom', 'dav1d'], text=True))
    subprocess.run([os.getenv('CXX', 'c++'), *flags, '-O2', '-Wall', HERE/'background.cc',
                    *objects, *libs, '-pthread', '-o', output], check=True)


def source_over(rgba, bits, prem, background):
    """Independent floating-point source-over with nearest rounding at output depth."""
    primary, secondary = (0xf139, 0x9401, 0x1017), (0x03d2, 0x46ac, 0xffff)
    size = 7 if background == 'checker' else 0
    if background == 'default':
        primary, secondary, size = (65535,)*3, (0xcccc,)*3, 16
    maximum = (1 << bits) - 1
    result = []
    for i in range(N):
        alpha = rgba[4*i + 3]
        tile = size and (i % 64 // size + i // 64 // size) % 2 == 0
        for c, b in zip(rgba[4*i:4*i+3], secondary if tile else primary):
            color = min(c, alpha) if prem else c * alpha / maximum
            result.append(round(color + (b >> (16 - bits)) * (maximum - alpha) / maximum))
    return pack(result, bits)


def compare(folder, original, codec, sampling, bits, prem):
    color, mask, _ = fixture(sampling, bits, bits, prem)
    (folder/'color.in').write_bytes(color)
    (folder/'alpha.in').write_bytes(mask)
    depth, flag = str(bits), str(int(prem))
    subprocess.run([TARGET/'debug/alpha-check', codec, depth, depth, flag, sampling],
                   cwd=folder, check=True)
    subprocess.run([TARGET/'debug/alpha-background', depth, flag, sampling, codec], cwd=folder, check=True)
    subprocess.run([original, codec, depth, flag], cwd=folder, check=True)

    def read(name):
        return (folder/name).read_bytes()

    def codes(buf):
        return buf if bits == 8 else struct.unpack(f'<{len(buf)//2}H', buf)

    source = read('input.ref')
    equal('input RGBA', source, read('rgba.preserve' if bits == 8 else 'le.preserve'))
    for bg in BACKGROUNDS:
        over = read(bg+'.over.rust')
        op = read(bg+'.op.rust')
        equal('SourceOver', over, source_over(codes(source), bits, prem, bg))
        equal('RGB operator', op, read(bg+'.op'))
        # For monochrome libheif flattens Y onto BT.601 background luma.
        direct = read(bg+'.ref')
        compat = read(bg+'.mono.rust') if sampling == '400' else op
        if sampling == '400':
            equal('monochrome background', compat, direct)
        pipeline = read(bg+'.pipeline.rust')
        equal('libheif public pipeline', pipeline, direct)
        if (direct == read('none.ref')) != (bits == 8 and sampling in ('422', '444')):
            raise ValueError('unexpected libheif background bypass')
        delta = [abs(a-b) for a, b in zip(codes(compat), codes(direct))]
        if len(delta) != 3*N:
            raise ValueError('unexpected RGB size')
        diff = sum(any(delta[i:i+3]) for i in range(0, 3*N, 3))
        yield dict(codec=codec, sampling=sampling, bits=bits, premultiplied=prem,
                   background=bg, pixels=N, order='8' if bits == 8 else 'LE+BE',
                   rgba_equal=True, source_over_equal=True, rgb_operator_equal=True,
                   background_luma=(sampling == '400'), public_decode_equal=(diff == 0),
                   public_same_as_none=(direct == read('none.ref')),
                   public_diff_pixels=diff, public_max_delta=max(delta), pipeline_equal=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prefix', type=Path, default=ROOT/'target/libheif-bench/install')
    parser.add_argument('--output', type=Path, default=TARGET/'alpha-background.csv')
    args = parser.parse_args()
    if sys.byteorder != 'little':
        parser.error('little-endian host required')
    subprocess.run(['cargo', 'build', '--manifest-path', HERE/'Cargo.toml', '--target-dir', TARGET,
                    '--offline', '--locked', '--bin', 'alpha-check', '--bin', 'alpha-background'],
                   cwd=ROOT, check=True)
    with TemporaryDirectory() as tmp:
        folder = Path(tmp).resolve()
        original = folder/'reference'
        build_reference(args.prefix.resolve(), original)
        rows = [row for args_ in product(('heic', 'avif'), SAMPLING, DEPTHS, (False, True))
                for row in compare(folder, original, *args_)]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='', encoding='utf-8') as f:
        writer = csv.DictWriter(f, fieldnames=rows[0].keys(), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    print(f"{len(rows)} RGB operator, source-over and public decode checks passed, "
          f"{sum(row['public_decode_equal'] for row in rows)} RGB-only results also matched the full pipeline")


if __name__ == '__main__':
    main()
