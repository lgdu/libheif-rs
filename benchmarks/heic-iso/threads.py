#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare Rust linear or encoded RGB from one and two or four workers outside timing."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryFile
from run import SIGNALS, operation, output_signal


def main():
    here = Path(__file__).resolve().parent
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--workers', choices=('2', '4'), default='4')
    p.add_argument('--signal', choices=SIGNALS, help='require this output in pixels.csv')
    p.add_argument('--pixels', type=Path, required=True)
    p.add_argument('--sdk', type=Path, default=here.parents[2]/'libde265-rs/target/de265/lib')
    p.add_argument('photos', nargs='+', type=Path)
    args = p.parse_args()
    env = dict(os.environ, LD_LIBRARY_PATH=str(args.sdk.resolve()), LD_BIND_NOW='1')
    for key in ['LD_PRELOAD', 'LD_AUDIT']:
        env.pop(key, None)
    if os.environ.get('TURBO_DIR'):
        env['LD_LIBRARY_PATH'] += ':' + os.environ['TURBO_DIR']
    with args.pixels.open() as f:
        rows = list(csv.DictReader(f))
    out = csv.writer(sys.stdout)
    signal = output_signal(rows[0], args.signal)
    out.writerow(['name', f'rgb{SIGNALS[signal][1]}_bytes',
                  'one_vs_four_equal' if args.workers == '4' else 'one_vs_two_equal'])
    for photo, row in zip(args.photos, rows, strict=True):
        output_signal(row, signal)
        op = operation('hdr', row['mode'], row.get('output_primaries') == 'Bt2020', signal)
        if row['verified'] != 'True':
            raise ValueError('expected a verified input')
        n = int(row['width']) * int(row['height']) * 6
        with TemporaryFile() as single, TemporaryFile() as parallel:
            for workers, dest in [('1', single), (args.workers, parallel)]:
                with photo.open('rb') as src:
                    subprocess.run([here/'bin/rust', workers, op], stdin=src, stdout=dest,
                                   env=env, timeout=120, check=True)
                if dest.tell() != n:
                    raise ValueError(f"{row['name']} wrong length")
                dest.seek(0)
            for _ in range(0, n, 1 << 20):
                if single.read(1 << 20) != parallel.read(1 << 20):
                    raise ValueError(f"{row['name']} inconsistent {signal} output")
            out.writerow([row['name'], n, True])
            sys.stdout.flush()


if __name__ == '__main__':
    main()
