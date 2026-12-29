#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Paired HEIC first-frame, timestamp lookup and packet traversal, including indexing."""
import csv
import os
import platform
import random
import re
import subprocess
import sys
from pathlib import Path

SEEK = {24: 'd384206b9eccc5c7', 21312: '3fdc9b18eeb9f23f', 106560: '4a7cdfca83d4b8ff'}
FIRST = '9a0818108b225000'
ROUNDS = 36


def workloads(p18):
    cases = [(n, mode) for n in SEEK for mode in ('first', 'seek')]
    if p18:
        cases.extend((106560, 'multi-' + mode) for mode in ('first', 'seek', 'raw'))
    return cases


def checksum(frames, mode):
    if mode == 'multi-raw':
        return '51d3673fe69f5520'
    return FIRST if mode.endswith('first') else SEEK[frames]


def main():
    rng = random.Random(175)
    commits = {v: Path(v + '.sha').read_text().strip() for v in ('before', 'after')}
    os.sched_setaffinity(0, {min(os.sched_getaffinity(0))})
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow('arch version commit frames mode trial order ns peak_kib digest'.split())
    split = sys.argv[1:] == ['--split']
    cases = [(21312, 'split')] if split else workloads(sys.argv[1:] == ['--p18'])
    for trial in range(-1, (100 if split else ROUNDS) + 1):
        rng.shuffle(cases)
        for frames, mode in cases:
            # Alternate order within each pair. Two complete warmup rounds are discarded.
            for order, version in enumerate(list(commits)[::1 if trial % 2 else -1]):
                filename = 'multi.heics' if mode.startswith('multi-') else f'{frames}.heics'
                p = subprocess.run(['./rss', './' + version, mode, filename],
                                   check=True, capture_output=True, text=True)
                count, digest, *times = p.stdout.split()
                labels = ['index', 'lookup'] if split else [mode]
                rss = re.fullmatch(r'peak_kib (\d+)\s*', p.stderr)
                expected = checksum(frames, mode)
                if int(count) != frames or digest != expected or not rss or min(*map(int, times), int(rss[1])) <= 0:
                    raise ValueError((version, frames, mode, p.stdout, p.stderr))
                if trial > 0:
                    for label, ns in zip(labels, times, strict=True):
                        writer.writerow([platform.machine(), version, commits[version], frames, label,
                                         trial, order, ns, rss[1], digest])


if __name__ == '__main__':
    main()
