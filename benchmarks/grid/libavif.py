#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check odd AVIF grid canvases with native libavif. Run after benchmarks/grid/build.sh."""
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

from check import ROOT, RUST, WORK, require, run, source

HERE = Path(__file__).resolve().parent
AVIF = ROOT / 'benchmarks/avif-gain'


def build(tmp, archive):
    sys.path.insert(0, str(AVIF))
    try:
        shared = runpy.run_path(str(AVIF/'check-libavif.py'))
    finally:
        sys.path.pop(0)
    revision = json.loads((AVIF/'official.json').read_text())['libavif']['rev']
    src, _ = shared['build'](tmp, archive, revision, strict_fp=True)
    reader = tmp/'grid-libavif'
    subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-I', src/'include',
                    HERE/'libavif.c', tmp/'build/libavif.a', *shlex.split(shared['pkg']('--libs')),
                    '-lm', '-pthread', '-o', reader], check=True)
    return reader


def verify(folder, reader, alpha, mode, workers):
    raw = source(alpha)
    (folder/'pixels').write_bytes(raw)
    run(folder, [RUST, 'write', 'avif', alpha, mode, workers])
    run(folder, [RUST, 'read', 'avif', '1', '8'])
    rust = (folder/'full.rust').read_bytes()
    native = subprocess.check_output([reader, alpha, mode], cwd=folder, timeout=60)
    require(len(raw) == len(rust) == len(native), 'unexpected grid buffer size')
    if mode == 'lossless':
        require(native == raw, 'lossless RGB(A) mismatch')
    if alpha != 'rgb':
        require(native[3::4] == rust[3::4] == raw[3::4], 'alpha mismatch')
    delta = max(abs(a-b) for a, b in zip(native, rust))
    require(delta <= int(mode == 'q80'), f'libavif to Rust RGB error {delta}')
    return dict(width=239, height=117, tile_width=96, tile_height=64, columns=3, rows=2,
                alpha=alpha, mode=mode, submission=workers, chroma='444', flags_equal=True,
                alpha_equal=True if alpha != 'rgb' else '',
                source_equal=True if mode == 'lossless' else '', rgb_max_abs=delta)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, help='pinned libavif tarball for offline use')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if not RUST.is_file():
        parser.error('run benchmarks/grid/build.sh first')
    os.umask(0o077)
    with TemporaryDirectory(dir=WORK) as work:
        tmp = Path(work)
        reader = build(tmp, args.archive)
        rows = [verify(tmp, reader, *case) for case in product(
            ('rgb', 'straight', 'prem'), ('lossless', 'q80'), ('serial', 'parallel', 'incremental'))]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='', encoding='utf-8') as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    print(f'{len(rows)} AVIF grids decoded by libavif, maximum RGB error {max(r["rgb_max_abs"] for r in rows)}')


if __name__ == '__main__':
    main()
