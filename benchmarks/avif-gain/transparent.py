#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify full RGBA16LE, then time four pinned libavif PQ/alpha gain samples."""
import argparse
import hashlib
import json
import os
from pathlib import Path

from public import fetch
from run import Bench, DEFAULT, check, digest, write

MANIFEST = Path(__file__).with_name('official.json')
CASES = (
    ('A1', 'color_grid_alpha_grid_gainmap_nogrid', 512, 600),
    ('A2', 'color_grid_gainmap_different_grid', 512, 600),
    ('A3', 'color_nogrid_alpha_nogrid_gainmap_grid', 128, 200),
    ('A4', 'unsupported_gainmap_writer_version_with_extra_bytes', 100, 100),
)


def samples(data, download=False):
    group = json.loads(MANIFEST.read_text())['libavif']
    prefix = 'https://raw.githubusercontent.com/AOMediaCodec/libavif/'+group['rev']+'/'
    for case, name, w, h in CASES:
        rel = 'tests/data/'+name+'.avif'
        dest = data/'libavif'/rel
        if not dest.is_file() and (data/dest.name).is_file():
            dest = data/dest.name  # Also accept the flat public.py cache.
        if download:
            dest.parent.mkdir(parents=True, exist_ok=True)
        entry = dict(url=prefix+rel, sha256=group['samples'][rel])
        yield case, fetch(entry, dest.parent, download), w, h


def verify(bench, case, src, w, h):
    reference, _ = bench.call('A', 'decode', src, 'display-rgba')
    rust, _ = bench.call('D', 'decode', src, 'display-rgba')
    check(len(reference) == w*h*8, case+' invalid RGBA16LE length')
    check(reference == rust, case+' RGBA16LE mismatch')
    check(len(set(zip(reference[6::8], reference[7::8]))) > 1, case+' constant alpha')
    return hashlib.sha256(reference).hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=DEFAULT)
    ap.add_argument('--data', type=Path)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--download', action='store_true')
    ap.add_argument('--verify-only', action='store_true')
    ap.add_argument('--rounds', type=int, default=12)
    args = ap.parse_args()
    check(args.rounds > 0, 'expected at least one trial')
    args.heic_decode = None
    os.umask(0o077)
    bench = Bench(args)
    files = list(samples(args.data or args.work/'official', args.download))
    rows = []
    # Finish all correctness checks before accepting any timing measurements.
    for case, src, w, h in files:
        expected = None
        for cpus in bench.cpus:
            os.sched_setaffinity(0, cpus)
            bench.threads = len(cpus)
            result = verify(bench, case, src, w, h)
            check(expected is None or result == expected, case+' parallel output changed')
            expected = result
            rows.append(dict(arch=bench.arch, case=case, file=src.name, threads=bench.threads,
                             width=w, height=h, rgba16_sha256=result))
    write(bench.out/'verified.csv', rows)
    bench.host.update(verified=len(rows), manifest=digest(MANIFEST),
                      transparent_script=digest(__file__), layout='RGBA16LE')
    (bench.out/'host.json').write_text(json.dumps(bench.host, indent=2)+'\n')
    if not args.verify_only:
        for case, src, w, h in files:
            for cpus in bench.cpus:
                os.sched_setaffinity(0, cpus)
                bench.threads = len(cpus)
                bench.timed(case, src, w, h, q='', alpha=True)


if __name__ == '__main__':
    main()
