#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare independently projected HEIC edits across files, chunks and passes."""
import argparse
import csv
import hashlib
from itertools import chain
from pathlib import Path
from tempfile import TemporaryDirectory

from interop import ROOT, require
from web_display import run as runtimes
from web_edited import PROGRAM, edited_tasks, read, word
from web_intervals import browser_runs
from web_tracks import record

PERIOD = sum(row[0] for row in PROGRAM)
PARTS = [1, 2, 7, 3, 13, 29, 127, 4093]


def repeat(payload, duration):
    # Our fixtures have v0 movie and track clocks. Only edit and movie
    # duration fields change. Leave the media duration and samples intact.
    data = bytearray(payload)
    for kind, delta, copies, old in [(b'mvhd', 20, 1, PERIOD), (b'tkhd', 24, 2, PERIOD),
                                      (b'elst', 4, 2, 0)]:
        require(data.count(kind) == copies, 'unexpected ' + repr(kind))
        for at in {data.index(kind), data.rindex(kind)}:
            pos = at + delta
            require(data[at+4] == 0 and read(data, pos) == old, 'unexpected duration')
            data[pos:pos+4] = word(1 if kind == b'elst' else duration)
    return data


def project(frames, duration, passes):
    end = min(duration, passes * PERIOD) * 1000
    result = []
    for offset in range(0, end, PERIOD * 1000):
        for frame in frames:
            first = offset + frame['timestamp']
            if first >= end:
                break
            result.append(dict(frame, timestamp=first, duration=min(frame['duration'], end - first)))
    return result


def fixtures(args, temp):
    data, paths = edited_tasks(args, temp)
    tasks, cases = [], {}
    for base in data:
        if base['error'] or not base['name'].startswith('edits'):
            continue
        source = paths[base['file']].read_bytes()
        for label, duration, cap in [
            ('once', PERIOD, 4), ('two', 2 * PERIOD, 4), ('partial', 2 * PERIOD + 166, 5),
            ('limit', 2 * PERIOD + 166, 2), ('default', 2 * PERIOD + 166, 1),
            ('tail-gap', PERIOD + 5, 3), ('infinite', 0xffffffff, 2),
        ]:
            name = base['name'] + '-' + label
            path = temp / (name + '.heic')
            path.write_bytes(source if duration == PERIOD else repeat(source, duration))
            cases[path.name] = path
            frames = project(base['frames'], duration, cap)
            opts = dict(base['options'], maxFrames=len(frames), maxTotalOutputBytes=len(frames)*16384,
                        maxInputBytes=path.stat().st_size)
            if label != 'default':
                opts['maxPasses'] = cap
            task = dict(base, name=name, file=path.name, frames=frames, options=opts,
                        measureUsage=True, trial=1)
            tasks.extend([task, dict(task, name=name+'-chunks', chunks=PARTS)])
            if label == 'partial':
                for key in ('maxFrames', 'maxTotalOutputBytes', 'maxInputBytes'):
                    tasks.append(dict(task, name=name+'-'+key, frames=[], error='limit',
                                      chunks=PARTS, options=dict(opts, **{key: opts[key]-1})))
    return tasks, cases


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', required=True, type=Path)
    ap.add_argument('--writer', type=Path, default=ROOT/'target/sequence-interop/rust')
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--node-only', action='store_true')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    args.edited = False
    args.movie_reference = args.work/'web_animation'
    args.fragment = args.work/'web_fragment'
    with TemporaryDirectory(dir=args.work) as directory:
        tasks, paths = fixtures(args, Path(directory))
        baseline = None
        rows = []
        node = next(runtimes(args, tasks, paths))
        results = [] if args.node_only else browser_runs(args, tasks, paths, [])
        for runtime, version, values in chain((node,), results):
            record(runtime, version, tasks, values, [], [])
            summaries = []
            for task, outcome in zip(tasks, values, strict=True):
                status, frames = outcome['status'], outcome['frames']
                digest = hashlib.sha256()
                for f in frames:
                    digest.update(f"{f['timestamp']},{f['duration']},{f['sha']}\n".encode())
                summaries.append((task['name'], task['options'].get('maxPasses', 1),
                                  status.get('error', 'decoded'), len(frames), digest.hexdigest()))
            if baseline is not None:
                require(baseline == summaries, runtime + ' differs from Node.js')
            baseline = summaries
            rows.extend((runtime, *r) for r in summaries)
            print(runtime, version, len(tasks), 'cases', sum(r[3] for r in summaries), 'frames')
    if args.node_only:
        return
    output = args.work/'web-passes.csv'
    with output.open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow(('runtime', 'case', 'max_passes', 'status', 'frames', 'timeline_and_rgba_sha256'))
        writer.writerows(rows)
    if args.check:
        require(output.read_bytes() == (ROOT/'docs/p20'/output.name).read_bytes(), 'pass regression')


if __name__ == '__main__':
    main()
