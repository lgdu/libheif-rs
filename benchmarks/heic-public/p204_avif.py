#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""AVIF RGB8 scores, whole-call attribution and controlled buffer replay on Linux."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import subprocess

import holdout
from perf import digest, require
from p20_goals import TRIALS

PREVIOUS = '2ffd7bd254170891ae62cdb0e3b2344f2e2a5cb9'
STAGE = 'pictures wall_ns cpu_ns caller_ns dav1d_ns pixels_ns'
HEAP = 'peak_bytes allocs scratch_bytes rgb_bytes'
REPLAY = 'chroma_id bits matrix full page_bytes reserve_ns touch_ns write_ns'
METER = ('wall_ns process_ns caller_ns dav1d_sum_ns dav1d_union_ns dav1d_cpu_ns '
         'calls callbacks contexts codec_threads')


def self_trial(binary, env, row, path, original, verify):
    """Clock the same decode boundary. RGB bytes and driver I/O are outside it."""
    mode = ('check-avif-rgb8' if verify else 'time-avif-rgb8') if original else (
        'rgb8' if verify else 'time-rgb8')
    result = subprocess.run([binary, path, str(row['cpus']), mode], env=env,
                            capture_output=True, check=True, timeout=120)
    header, rgb = result.stdout.split(b'\n', 1)
    w, h = row['width'], row['height']
    if verify:
        require(header == f'{w} {h} 8'.encode() and len(rgb) == w*h*3
                and sha256(rgb).hexdigest() == row['rgb_sha256'], 'self worker RGB8')
    else:
        require(not rgb and header.startswith(f'{w} {h} {w*h*3} '.encode()), 'self output layout')
    line, = [s for s in result.stderr.splitlines() if s.startswith(b'AVIF_SELF ')]
    observed = dict(zip(METER.split(), map(int, line.split()[1:]), strict=True))
    grid = row['grid']
    require(observed['contexts'] == (4 if grid else 1) and
            observed['codec_threads'] == (1 if grid else row['cpus']), 'unexpected dav1d workers')
    require(0 < observed['dav1d_union_ns'] < observed['wall_ns']
            and observed['dav1d_sum_ns'] >= observed['dav1d_union_ns'], 'API interval union')
    if not grid or row['cpus'] == 1:
        require(observed['dav1d_sum_ns'] == observed['dav1d_union_ns'], 'overlapping adapter calls')
    cpu = observed['process_ns' if grid else 'caller_ns']
    require(0 < observed['dav1d_cpu_ns'] < cpu, 'invalid CPU attribution')
    require(observed['calls'] >= 6 * observed['contexts'], 'incomplete instrumentation')
    return observed


def measure_self(data, report, meter):
    native = holdout.STACK / 'native/lib'
    env = dict(os.environ, LD_LIBRARY_PATH=f'{meter}:{native}', LD_BIND_NOW='1')
    binaries = {'upstream': meter / 'reference-self', 'rust': meter / 'rust-self'}
    report['meter'] = {'libheif': digest(meter / 'libheif.so.1')}
    for key, binary in binaries.items():
        linked = subprocess.check_output(['ldd', binary], env=env, text=True)
        match = re.search(r'libdav1d\.so\.6 => (.*?) \(', linked)
        require(match and (native/'libdav1d.so.6').samefile(match[1]), 'wrong measured dav1d')
        match = re.search(r'libheif\.so\.1 => (.*?) \(', linked)
        require((match and (meter/'libheif.so.1').samefile(match[1])) if key == 'upstream'
                else not match, 'wrong measured libheif')
        report['meter'][key] = digest(binary)
    samples = dict(holdout.inputs(data, False, avif_only=True))
    for row in report['rows']:
        os.sched_setaffinity(0, report['cpus'][:row['cpus']])
        path = samples[row['label']]
        observed = {key: [] for key in binaries}
        for trial in range(-3, TRIALS):
            for key in list(binaries)[::1 if trial % 2 == 0 else -1]:
                sample = self_trial(binaries[key], env, row, path, key == 'upstream', trial == -3)
                if trial >= 0:
                    observed[key].append(sample)
        row['self'] = observed
        print(row['label'], row['cpus'], 'verified paired self times', flush=True)


def diagnostic(exe, env, row, path, mode, verify):
    if mode == 'previous':
        command = [exe.with_name('p203-stages'), path, 'verify' if verify else 'time']
        if row['cpus'] == 2:
            command.append('parallel')
    else:
        command = [exe, path, str(row['cpus']), mode] + (['verify'] if verify else [])
    raw = subprocess.check_output(command, env=env, timeout=120)
    header, pixels = raw.split(b'\n', 1)
    values = list(map(int, header.split()))
    if mode == 'previous':
        # The old worker emits the caller time first, only for parallel decodes.
        caller = values.pop(0) if row['cpus'] == 2 else None
        values.insert(6, caller)
    w, h, size, *data = values
    require((w, h, size) == (row['width'], row['height'], row['width'] * row['height'] * 3),
            'diagnostic dimensions')
    if verify:
        require(len(pixels) == size and sha256(pixels).hexdigest() == row['rgb_sha256'],
                f"{mode}: RGB bytes differ on {row['label']}")
    else:
        require(not pixels, 'unexpected diagnostic transfer')
    fields = {'stage': STAGE, 'previous': STAGE, 'heap': HEAP}.get(mode, REPLAY)
    sample = dict(zip(fields.split(), data, strict=True))
    if mode in ('stage', 'previous'):
        require((sample['pictures'] > 1) == bool(row['grid']) and min(x for x in data if x is not None) > 0,
                'missing codec or output span')
        if row['cpus'] == 1:
            require(sample['wall_ns'] >= sample['dav1d_ns'] + sample['pixels_ns'],
                    'overlapping single-CPU spans')
    elif mode == 'heap':
        require(sample['rgb_bytes'] == size and sample['peak_bytes'] >= size and sample['allocs'] > 0,
                'inconsistent output accounting')
    else:
        require(sample['bits'] == row['bits'] and sample['write_ns'] > 0,
                'unexpected conversion depth or duration')
        require((sample['reserve_ns'] > 0 and sample['touch_ns'] > 0) if mode == 'resident'
                else (sample['reserve_ns'] == sample['touch_ns'] == 0), 'unexpected pre-touch cost')
    return sample


def profile(data, report):
    exe = holdout.BIN / 'avif-output'
    native = holdout.STACK / 'native/lib'
    env = dict(os.environ, LD_LIBRARY_PATH=str(native), LD_BIND_NOW='1')
    old = exe.with_name('p203-stages')
    for binary in (exe, old):
        linked = subprocess.check_output(['ldd', binary], env=env, text=True)
        match = re.search(r'libdav1d\.so\.6 => (.*?) \(', linked)
        require(match and (native/'libdav1d.so.6').samefile(match[1]) and 'libheif.so' not in linked,
                'unmatched diagnostic decoder')
    report['diagnostic'] = digest(exe)
    report['previous_diagnostic'] = digest(old)
    require(report['diagnostic'] != report['avif_worker'], 'timing worker must not include diagnostics')
    samples = dict(holdout.inputs(data, False, avif_only=True))
    # Two paired measurements. Swap the order within and between pairs.
    schedule = [
        ('stage', 'previous', 'fresh', 'resident'),
        ('previous', 'stage', 'resident', 'fresh'),
        ('fresh', 'resident', 'previous', 'stage'),
        ('resident', 'fresh', 'stage', 'previous'),
    ]
    for row in report['rows']:
        path = samples[row['label']]
        os.sched_setaffinity(0, report['cpus'][:row['cpus']])
        # Keep wire verification and instrumented heap accounting outside
        # all timing trials. A warmup always runs in an independent process.
        checks = {m: diagnostic(exe, env, row, path, m, True)
                  for m in ('heap', *schedule[0])}
        row['heap'] = [checks['heap']] + [diagnostic(exe, env, row, path, 'heap', False)
                                          for _ in range(2)]
        trials = []
        for trial in range(-2, TRIALS):
            values = {m: diagnostic(exe, env, row, path, m, False) for m in schedule[trial % len(schedule)]}
            fresh, reuse = values['fresh'], values['resident']
            for field in REPLAY.split()[:5]:
                require(fresh[field] == reuse[field] == checks['fresh'][field] == checks['resident'][field],
                        'inconsistent input planes')
            if trial >= 0:
                trials.append(values)
        row['diagnostics'] = trials
        print(row['label'], row['cpus'], 'verified output, heap and isolated replay', flush=True)


def run(data, revision, meter):
    require(re.fullmatch('[a-f0-9]{40}', revision), 'expected a pinned revision')
    cpus = sorted(os.sched_getaffinity(0))
    require(len(cpus) >= 2, 'two logical CPUs required')
    report = dict(arch=platform.machine(), cpus=cpus[:2], revision=revision, previous=PREVIOUS,
                  rustc=subprocess.check_output(['rustc', '-V'], text=True).strip(), rows=[])
    try:
        holdout.avif(data, report, previous=holdout.BIN/'p203')
        measure_self(data, report, meter)
        profile(data, report)
    finally:
        os.sched_setaffinity(0, cpus)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--download', action='store_true')
    parser.add_argument('--meter', type=Path, required=True)
    args = parser.parse_args()
    args.data.mkdir(exist_ok=True, parents=True)
    list(holdout.inputs(args.data, args.download, avif_only=True))
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    report = run(args.data, revision, args.meter.resolve())
    args.output.write_text(json.dumps(report, separators=(',', ':')) + '\n')


if __name__ == '__main__':
    main()
