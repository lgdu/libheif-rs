#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read the 36 transparent AVIF cases from gain.py with pinned native libavif.

Run after benchmarks/alpha/check.sh, or build its gain-alpha worker separately.
The --archive option uses a local copy of the pinned libavif tarball. All media
is regenerated in a temporary directory. This is a functional check only.

All rows check parsing of Alpha, prem and gain. Different bit depths must fail
at avifDecoderNextImage. Blank fields mean no decoded planes were available.
For matching depths, rgba16_replay_equal compares avifImageApplyGainMap against
explicit signal-domain unassociation followed by avifRGBImageApplyGainMap.
Both paths share libavif's scaling and gain math. This checks the prem flag
and arithmetic, without claiming that libavif and Rust render identical HDR.
flipped_partial_rgb_pixels counts partially covered pixels whose RGB changes
when only prem is inverted. alpha16_rounding_pixels compares to exact integer
scaling. zero_alpha_nonblack_pixels includes RGB from the nonzero base offset.
"""
import argparse
import csv
from itertools import product
import json
import os
from pathlib import Path
import runpy
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
AVIF = HERE.parent/'avif-gain'
TRANSFER = {'sdr': 13, 'pq': 16, 'hlg': 18}


def build(tmp, archive):
    # Resolve check-libavif.py's sibling run.py instead of alpha/run.py.
    sys.path.insert(0, str(AVIF))
    try:
        shared = runpy.run_path(str(AVIF/'check-libavif.py'))
    finally:
        sys.path.pop(0)
    revision = json.loads((AVIF/'official.json').read_text())['libavif']['rev']
    source, _ = shared['build'](tmp, archive, revision, strict_fp=True)
    reader = tmp/'gain-libavif'
    subprocess.run(['cc', '-std=c11', '-O2', '-ffp-contract=off', '-Wall', '-Wextra',
                    '-I', source/'include', HERE/'gain-libavif.c', tmp/'build/libavif.a',
                    *shlex.split(shared['pkg']('--libs')), '-lm', '-pthread', '-o', reader],
                   check=True)
    return reader


def cases(reference):
    # Four RGBA output checks in gain.py refer to the same encoded file.
    with reference.open(newline='', encoding='utf-8') as f:
        inputs = [(r['transfer'], int(r['alpha_bits']), r['input'], int(r['gain_channels']))
                  for r in csv.DictReader(f) if r['codec'] == 'avif'
                  and r['threads'] == '1' and r['output'] == 'straight']
    expected = set(product(TRANSFER, (8, 10, 12), ('straight', 'prem'), (1, 3)))
    if len(inputs) != len(expected) or set(inputs) != expected:
        raise ValueError('expected all 36 AVIF inputs in the libheif comparison')
    return inputs


def verify(worker, reader, tmp, transfer, depth, mode, channels):
    subprocess.run([worker, 'avif', transfer, str(depth), mode, str(channels)],
                   cwd=tmp, check=True, timeout=60)
    result = subprocess.check_output(
        [reader, tmp/'source.heif', str(TRANSFER[transfer]), str(depth),
         str(int(mode == 'prem')), str(channels)], text=True, timeout=60).split()
    color = 8 if transfer == 'sdr' else 10
    width, height = (64, 32) if channels == 1 else (54, 27)
    decoded = depth == color
    if decoded:
        if result[0] != 'AVIF_RESULT_OK':
            raise ValueError('matching color and alpha depth must decode')
        changed, rounding, transparent = map(int, result[1:])
    else:
        if result != ['AVIF_RESULT_DECODE_ALPHA_FAILED']:
            raise ValueError('unexpected mixed-depth result')
        changed = rounding = transparent = ''
    return dict(codec='avif', transfer=transfer, color_bits=color, alpha_bits=depth,
                input=mode, base_tiles=2 if transfer == 'sdr' and channels == 3 else 1,
                gain_channels=channels, gain_width=width, gain_height=height, pixels=128*64,
                alpha_present=True, flag_equal=True, gain_present=True, decode=result[0],
                native_alpha_equal=True if decoded else '', gain_equal=True if decoded else '',
                rgba16_replay_equal=True if decoded else '', flipped_partial_rgb_pixels=changed,
                alpha16_rounding_pixels=rounding, zero_alpha_nonblack_pixels=transparent)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--reference', type=Path, default=ROOT/'docs/gain-alpha.csv')
    parser.add_argument('--work', type=Path, default=ROOT/'target/alpha-oracle')
    parser.add_argument('--archive', type=Path, help='pinned libavif source archive for offline use')
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    work = args.work.resolve()
    worker = work/'debug/gain-alpha'
    if not worker.is_file():
        parser.error('build gain-alpha with benchmarks/alpha/check.sh first')
    inputs = cases(args.reference)
    with TemporaryDirectory(dir=work) as folder:
        tmp = Path(folder)
        reader = build(tmp, args.archive)
        rows = [verify(worker, reader, tmp, *case) for case in inputs]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='', encoding='utf-8') as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    success = sum(r['decode'] == 'AVIF_RESULT_OK' for r in rows)
    print(f'{len(rows)} parsed, {success} rendered and replayed, '
          f'{len(rows)-success} mixed-depth inputs rejected by native libavif')


if __name__ == '__main__':
    main()
