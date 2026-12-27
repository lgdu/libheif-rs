#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate P18 worker observations against the native control and report medians."""
import argparse
from collections import defaultdict
from itertools import product
from pathlib import Path
from statistics import median

from p175_report import ARCHES, read, require, write
from perf import FIXTURES

FIELDS = 'arch commit sample cpus trial rgb_sha256 tiles workers direct wall_ns codec_ns rgb_ns copy_ns'
MEASURES = FIELDS.split()[6:]


def summarize(files, output):
    commits = {r['arch']: r['commit'] for r in read(output / 'builds.csv')}
    pixels = {(r['arch'], r['sample'], int(r['cpus'])): r['rgb_sha256']
              for r in read(output / 'decode.csv') if r['codec'] == 'HEIC-control'}
    groups = defaultdict(dict)
    expected = list(product(ARCHES, [label for label, _ in FIXTURES[2:]], [1, 2]))
    for path in files:
        for row in read(path):
            arch, sample, n = row['arch'], row['sample'], int(row['cpus'])
            key, trial = (arch, sample, n), int(row['trial'])
            require(key in expected and commits[arch] == row['commit'], key)
            require(pixels[key] == row['rgb_sha256'], key)
            require(1 <= trial <= 12 and trial not in groups[key], (key, trial))
            tiles, workers, direct, wall, codec, rgb, copy = [int(row[k]) for k in MEASURES]
            require(0 < workers <= n and workers <= tiles and 0 <= direct <= tiles, key)
            require(min(wall, codec, rgb) > 0 and copy >= 0, key)
            # Per-thread timers overlap in parallel. Never compute a residual
            # or interpret their sum as a fraction of end-to-end time there.
            if n == 1:
                require(codec + rgb + copy <= wall, key)
            groups[key][trial] = row
    raw, summary = [], []
    for key in expected:
        group = groups[key]
        require(len(group) == 12, key)
        require(len({r['tiles'] for r in group.values()}) == 1, key)
        rows = [group[i] for i in sorted(group)]
        raw.extend([r[k] for k in FIELDS.split()] for r in rows)
        summary.append([*key, len(rows), *(median(int(r[k]) for r in rows) for k in MEASURES)])
    write(output / 'grid-trials.csv', FIELDS, raw)
    write(output / 'grid-stages.csv', 'arch sample cpus n ' + ' '.join(MEASURES), summary)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('files', nargs=2, type=Path)
    cli.add_argument('--output', type=Path, required=True)
    args = cli.parse_args()
    summarize(args.files, args.output)
