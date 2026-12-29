#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile paired P17–P19 sequence timings and HEIC RGB8 control paths."""
import argparse
import csv
from collections import defaultdict
from itertools import product
from math import ceil
from pathlib import Path
from statistics import geometric_mean, median

from p175_latency import ROUNDS, checksum, workloads

ARCHES = ('aarch64', 'x86_64')
PRIOR = 'cca9a34d0e4a9ac5bee4eef26cd1f5e467476311'
P17 = '41972823842ab1368ab9c5a68b15a0486103f1b1'
P18 = '08e392dd734302442934a0175ac2fe786a5b9802'
SPLIT_ROUNDS = 100


def require(ok, why):
    if not ok:
        raise ValueError(why)


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def write(path, fields, rows):
    with path.open('w') as f:
        w = csv.writer(f, lineterminator='\n')
        w.writerow(fields.split())
        w.writerows(rows)


def latency(files, output, current, p18=False, p19=False):
    if p19:
        prior, versions = P18, ('p18', 'p19')
    elif p18:
        prior, versions = P17, ('p17', 'p18')
    else:
        prior, versions = PRIOR, ('p16', 'p17')
    require(current != prior, 'identical revisions')
    commits = {'before': prior, 'after': current}
    summarize(files, output, commits, versions, workloads(p18 or p19), ROUNDS, 'latency')
    if p19:
        split = [path.with_name('split.csv') for path in files]
        cases = [(21312, 'index'), (21312, 'lookup')]
        summarize(split, output, commits, versions, cases, SPLIT_ROUNDS, 'split')


def summarize(files, output, commits, versions, cases, rounds, name):
    records = defaultdict(dict)
    headers = 'arch version commit frames mode trial order ns peak_kib digest'
    raw = []
    for filename in files:
        rows = read(filename)
        require(len(rows) == rounds * 2 * len(cases) and len({r['arch'] for r in rows}) == 1, filename)
        for r in rows:
            arch, version, mode = r['arch'], r['version'], r['mode']
            n, i, ns, rss = (int(r[k]) for k in ('frames', 'trial', 'ns', 'peak_kib'))
            key = arch, n, mode, version
            require(arch in ARCHES and (n, mode) in cases and version in commits, key)
            require(r['commit'] == commits[version] and int(r['order']) == ((i + (version == 'before')) % 2), key)
            require(r['digest'] == checksum(n, mode), key)
            require(0 < i <= rounds and i not in records[key] and min(ns, rss) > 0, key)
            records[key][i] = ns, rss
            raw.append([r[k] for k in headers.split()])
    if name == 'split':
        # The two timers share one process and one RSS observation. Calculate
        # totals within each trial before computing medians or percentiles.
        for arch, version in product(ARCHES, commits):
            index = records[arch, 21312, 'index', version]
            lookup = records[arch, 21312, 'lookup', version]
            require(index.keys() == lookup.keys(), (arch, version))
            for i, (ns, rss) in index.items():
                require(rss == lookup[i][1], (arch, version, i, 'different process peaks'))
                records[arch, 21312, 'total', version][i] = ns + lookup[i][0], rss
        cases = [*cases, (21312, 'total')]
    summary = []
    for arch, (n, mode) in product(ARCHES, cases):
        row = [arch, n, mode, rounds]
        for version in commits:
            times = records[arch, n, mode, version]
            require(len(times) == rounds, (arch, n, mode, version))
            ns, rss = zip(*times.values())
            row.extend([median(ns), sorted(ns)[ceil(.95 * rounds)-1], max(rss)])
        summary.append(row)
    write(output / f'{name}-trials.csv', headers, raw)
    metrics = ' '.join(f'{v}_{k}' for v in versions for k in ('median_ns', 'p95_ns', 'peak_kib'))
    write(output / f'{name}.csv', 'arch frames mode n ' + metrics, summary)


def controls(output):
    # Only grids are run at both budgets. Compare exactly the same inputs between
    # budgets, never a ten-file mean with an eight-file mean.
    groups = []
    for arch in ARCHES:
        rows = [r for r in read(output/'decode.csv') if r['codec'] == 'HEIC-control' and r['arch'] == arch]
        single, dual = [{r['sample']: r for r in rows if r['cpus'] == cpu} for cpu in ('1', '2')]
        require(len(rows) == 18 and len(single) == 10 and len(dual) == 8 and dual.keys() < single.keys(), arch)
        for name, r in dual.items():
            require(r['rgb_sha256'] == single[name]['rgb_sha256'], name)
        for kind, cpus, table in [('untiled', 1, {k: v for k, v in single.items() if k not in dual}),
                                  ('grid', 1, {k: single[k] for k in dual}), ('grid', 2, dual)]:
            def ratio(a, b, unit):
                return geometric_mean(float(a[k][unit]) / float(b[k][unit]) for k in table)
            speed = geometric_mean(float(r['upstream_ns']) / float(r['rust_ns']) for r in table.values())
            rss = geometric_mean(float(r['rust_kib']) / float(r['upstream_kib']) for r in table.values())
            groups.append([arch, kind, cpus, len(table), round(speed, 4), round(100*(1-rss), 2),
                           *[round(ratio(single, dual, k+'_ns'), 4) if cpus == 2 else ''
                             for k in ('upstream', 'rust')]])
    write(output/'native-paths.csv', 'arch path cpus n speedup saved_percent upstream_1_to_2 rust_1_to_2', groups)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('files', nargs=2, type=Path)
    parser.add_argument('--output', required=True, type=Path, help='directory containing p14_report results')
    phase = parser.add_mutually_exclusive_group()
    phase.add_argument('--p18', action='store_true')
    phase.add_argument('--p19', action='store_true',
                       help='compare P18 with P19, including split.csv alongside each latency.csv')
    args = parser.parse_args()
    builds = read(args.output / 'builds.csv')
    require(sorted(r['arch'] for r in builds) == list(ARCHES) and builds[0]['commit'] == builds[1]['commit'],
            'mixed measurement sources')
    controls(args.output)
    latency(sorted(args.files), args.output, builds[0]['commit'], args.p18, args.p19)
