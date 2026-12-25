#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay public animated tracks through the dual-codec decoder."""
import argparse
import csv
import io
from pathlib import Path

from interop import ROOT, require, run

BASELINE = ROOT/'docs/sequence-dynamic-public.csv'


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    parser.add_argument('--avif-data', type=Path, required=True)
    parser.add_argument('--heic-data', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow('codec source path frames seeks native_planes timing end'.split())
    for fmt, root, manifest in [
            ('heic', args.heic_data, ROOT/'benchmarks/heic-public/seek-samples.csv'),
            ('avif', args.avif_data, ROOT/'docs/avif-tracks.csv')]:
        with manifest.open() as f:
            rows = list(csv.DictReader(f))
        for r in rows:
            src = r.get('repository', r.get('source'))
            path = root/src/r['path']
            n = r.get('rust_frames', r.get('frames'))
            end = 'missing-alpha' if r.get('result') == 'missing-alpha' else 'eof'
            proc = run(args.work/'rust', 'dynamic-public', fmt, path, n, end)
            frames, jumps = map(int, proc.stdout.split())
            require(frames == int(n) and jumps == 2*min(3, frames), 'incomplete playback')
            print(fmt, path.name, frames, jumps, end, flush=True)
            table.writerow([fmt, src, r['path'], frames, jumps, 'exact', 'exact', end])
    data = buf.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'public dynamic playback changed')
    (args.work/BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
