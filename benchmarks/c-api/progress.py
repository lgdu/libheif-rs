#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay synthetic Grid progress against the original and Rust providers.

Run after benchmarks/grid/build.sh. Positive cancellation targets count
all polls, negative ones select the caller thread's own dispatch loop.
"""

import argparse
from collections import Counter
import csv
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from compare import BENCH, LIB, ROOT, TARGET, require

sys.path.insert(0, str(BENCH / 'grid'))
from check import WORK, RUST, run, source  # noqa: E402
from native import source as planar  # noqa: E402

COLUMNS = ('codec fixture threads cancel_at strict code subcode rgba8_fnv64 warnings '
           'warning_codes polls worker_updates events').split()
NESTED = ('grid-grid', 'grid-iden-grid', 'alpha-grid-grid-sdr-straight-0')
SHAPES = ('iden-chain', 'iden-grid', 'grid-mixed', 'grid-repeated', 'grid',
          'alpha-coded-sdr-straight-0', *NESTED)


def generate(folder, codec):
    (folder / 'pixels').write_bytes(source('straight'))
    run(folder, [RUST, 'write', codec, 'straight', 'lossless', 'serial'])
    (folder / 'source').write_bytes(planar(1, 8, 13, 160, 80))
    run(folder, [WORK / 'debug/grid-derived', 'write', codec, '1', '8', '13', '160', '80'])
    run(folder, [WORK / 'debug/grid-nested-aux', 'write-graphs', codec])


def probes():
    for shape in SHAPES:
        for threads in (0, 1, 4):
            yield shape, threads, 0, 0
            if shape != 'iden-chain':
                yield shape, threads, 1, 0
            if shape == 'grid':
                # End of the first grid, transition to the independently
                # scheduled alpha grid, and end of the alpha grid.
                for poll in (3, 6, 7, 12):
                    yield shape, threads, poll, 0
            if shape in NESTED:
                if threads == 4:
                    # Avoid racing the cancellation of two distinct children.
                    yield shape, threads, -2, 0
                else:
                    for poll in (2, 3):
                        for strict in (0, 1):
                            yield shape, threads, poll, strict


def probe(client, library, path, threads, poll, strict):
    env = dict(os.environ, LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (str(library.parent), env.get('LD_LIBRARY_PATH'))))
    args = [client, library, path, str(threads), str(poll), str(strict)]
    out = subprocess.check_output(args, text=True, env=env, timeout=60)
    row = out.rstrip('\n').split(',')
    require(len(row) == 8, f'bad Grid result: {out!r}')
    return row


def compare(args):
    reference = (args.prefix / 'lib/libheif.so.1').absolute()
    rust = args.rust.absolute()
    require(not rust.samefile(reference), 'expected two distinct libraries')
    client = args.work / 'progress'
    rows = []
    for codec in ('heic', 'avif'):
        with TemporaryDirectory(dir=args.work) as tmp:
            folder = Path(tmp)
            generate(folder, codec)
            for shape, threads, poll, strict in probes():
                key = [codec, shape, threads, poll, strict]
                a, b = [probe(client, lib, folder / (shape + '.heif'), threads, poll, strict)
                        for lib in (reference, rust)]
                require(a == b, f'{key}\nlibheif: {a}\nRust: {b}')
                rows.append(key + a)
    require(len(rows) == 180, 'incomplete progress probes')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--prefix', type=Path, default=LIB / 'install')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = compare(args)
    output = args.work / 'c-progress.csv'
    golden = ROOT / 'docs' / output.name
    require(output.resolve() != golden.resolve(), 'do not overwrite baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(COLUMNS)
        writer.writerows(rows)
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), 'progress results changed')
    print(output.name, Counter((r[5], r[8]) for r in rows))


if __name__ == '__main__':
    main()
