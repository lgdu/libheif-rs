#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Single-thread ISO HDR stage diagnostics, separate from A/D acceptance runs.

Build the normal workers with build.sh, then build stage-rust separately with
--features stage --target-dir "$GAIN_WORK/cargo". Run with --work "$GAIN_WORK"
and --data pointing to the public.py cache. Add --official pointing to the
official.py cache or a flat directory with the four libavif alpha samples.

Each trial is one fresh process pinned to one CPU. Input, byte comparison
against decode-rust, and stdout are outside the decode timer. Components
are exclusive wall spans. CPU is whole-process time and reported separately.
The summary selects by median wall time (mean of the central two trials for
even counts), preserving the sum of the component times.
"""
import argparse
import json
import os
from pathlib import Path
import platform
import subprocess

from public import MANIFEST, fetch
from run import DEFAULT, check, write
from transparent import samples as alpha_samples

COMPONENTS = ('dav1d', 'pixels', 'compose', 'other')
TIMES = ('wall', 'cpu', *COMPONENTS)
FIELDS = ('bytes', 'pictures', *(name+'_ns' for name in TIMES))


def samples(data, official):
    for entry in json.loads(MANIFEST.read_text()):
        if entry['measure']:
            yield entry['case'], fetch(entry, data, False), 'rgb'
    if official is not None:
        for case, path, _, _ in alpha_samples(official):
            yield case, path, 'rgba'


def trial(line, size):
    row = dict(zip(FIELDS, map(int, line.split()), strict=True))
    check(row['bytes'] == size and row['pictures'] >= 2, 'incomplete decode')
    check(all(row[key] > 0 for key in FIELDS if key != 'other_ns'), 'missing stage')
    total = sum(row[name+'_ns'] for name in COMPONENTS)
    check(row['other_ns'] >= 0 and total == row['wall_ns'], 'inconsistent wall times')
    return row


def summarize(rows):
    ordered = sorted(rows, key=lambda r: r['wall_ns'])
    n = len(rows)
    mid = ordered[(n-1)//2:n//2+1]
    check(all(r['pictures'] == mid[0]['pictures'] for r in rows), 'picture count changed')
    ns = {k: sum(r[k+'_ns'] for r in mid)/len(mid) for k in TIMES}
    return dict(rounds=n, pictures=mid[0]['pictures'], bytes=mid[0]['bytes'],
                **{k+'_ms': ns[k]/1e6 for k in TIMES},
                **{k+'_pct': ns[k]*100/ns['wall'] for k in COMPONENTS})


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=DEFAULT)
    ap.add_argument('--data', type=Path)
    ap.add_argument('--official', type=Path)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--rounds', type=int, default=5)
    arch = platform.machine()
    ap.add_argument('--cpu', type=int, default=1 if arch == 'aarch64' else 4)
    args = ap.parse_args()
    check(args.rounds >= 1, 'expected at least one trial')
    check(args.cpu in os.sched_getaffinity(0), 'unavailable CPU')
    os.sched_setaffinity(0, {args.cpu})
    args.output.mkdir(parents=True, exist_ok=False)
    worker = args.work/'cargo/release/stage-rust'
    production = args.work/'bin/decode-rust'
    trials, summary = [], []
    for case, path, layout in samples(args.data or args.work/'public', args.official):
        def run(*cmd):
            with path.open('rb') as src:
                return subprocess.check_output(cmd, stdin=src, timeout=90)

        mode = 'display-rgba' if layout == 'rgba' else 'display-hdr'
        expected = run(production, '1', mode)
        check(expected and run(worker, layout, 'pixels') == expected, case+' output differs')
        size = len(expected)
        del expected
        info = dict(arch=arch, threads=1, cpu=args.cpu, case=case, layout=layout, file=path.name)
        trial(run(worker, layout), size)  # discarded warm-up
        rows = [trial(run(worker, layout), size) for _ in range(args.rounds)]
        trials.extend(dict(**info, trial=i, **r) for i, r in enumerate(rows, 1))
        s = summarize(rows)
        summary.append(dict(**info, **s))
        print(case, f"{s['wall_ms']:.3f} ms", *(f"{k} {s[k+'_pct']:.1f}%" for k in COMPONENTS),
              flush=True)
    write(args.output/'trials.csv', trials)
    write(args.output/'summary.csv', summary)


if __name__ == '__main__':
    main()
