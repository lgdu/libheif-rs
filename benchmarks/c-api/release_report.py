#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile both complete native P13 report directories. A missing table fails the run."""
import argparse
from collections import Counter
import csv
from pathlib import Path
import re

from compare import require
from encode import check, DOCS, PUBLIC

ARCHES = ('aarch64', 'x86_64')
FIXED = ('abi/abi-rust abi/abi-symbols abi/abi-layout abi/abi-excluded reader limits warnings '
         'metadata-cases relation-cases profile-cases write-controls author derived areas brands display '
         'extensions optional sequences plugins discovery read sequences-public').split()


def read(path):
    with path.open(newline='') as f:
        rows = list(csv.DictReader(f))
    require(rows and all(None not in r and None not in r.values() for r in rows), f'invalid table {path}')
    return rows


def report(arch, folder):
    # Compare frozen evidence directly, even if the producer exited before its own --check.
    for table in FIXED:
        part = Path(table)
        name = f'c-{part.name}.csv'
        actual = folder/part.parent/name
        require(actual.read_bytes() == (DOCS/name).read_bytes(), f'{arch}: unexpected {name}')
    tests = (folder/'capi.txt').read_text()
    passed = re.findall(r'^test (.+) \.\.\. ok$', tests, re.M)
    layouts = [k for k in passed if k.startswith('layout::') or k.endswith(('::c_layout', '::public_parameter_layout'))]
    require(len(set(layouts)) >= 12 and len(passed) == len(set(passed)) >= 38 and
            f'test result: ok. {len(passed)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;' in tests,
            f'{arch}: incomplete Rust checks')
    images = read(folder/'c-read.csv')
    counts = Counter(r['result'] for r in images)
    require(counts == {'exact': 350, 'both-rejected': 6, 'only-rust': 1}, 'changed public results')
    exports = read(folder/'abi/c-abi-rust.csv')
    require(Counter(r['elf_type'] for r in exports) == {'FUNC': 465, 'OBJECT': 1}, 'incomplete export set')
    summary = dict(arch=arch, exports=len(exports), rust_tests=len(passed), layouts=len(layouts),
                   heic=sum(r['set'] == 'HEIC' for r in images), avif=sum(r['set'] == 'AVIF' for r in images),
                   exact=counts['exact'], both_rejected=counts['both-rejected'], only_rust=counts['only-rust'],
                   frames=len(read(folder/'c-sequences-public.csv')))
    quality = []
    for label, filename in [('synthetic', 'c-encode.csv'), ('public', 'c-encode-public.csv')]:
        rows = read(folder/filename)
        for row in rows:
            for key in ('same_file', 'same_pixels', 'same_mdat'):
                row[key] = int(row[key])
        check(rows, folder/filename)
        for codec in ('heic', 'avif'):
            group = [r for r in rows if r['codec'] == codec]
            for r in group:
                require(r['same_pixels'] == r['same_mdat'] == 1 and
                        all(r['original_'+k] == r['rust_'+k] for k in
                            ('decoded_sha256', 'bytes', 'psnr', 'max', 'alpha_psnr', 'alpha_max')),
                        f'{arch}: encoding drift for {r["path"]}')
            quality.append(dict(arch=arch, codec=codec, sources=label, cases=len(group),
                                equal_files=sum(r['same_file'] for r in group),
                                equal_pixels=sum(r['same_pixels'] for r in group),
                                equal_mdat=sum(r['same_mdat'] for r in group),
                                original_bytes=sum(int(r['original_bytes']) for r in group),
                                rust_bytes=sum(int(r['rust_bytes']) for r in group)))
    rgb = read(folder/'c-rgb8.csv')
    verify_rgb(arch, rgb)
    rounding, = read(folder/'c-rounding.csv')
    require(rounding['arch'] == arch and rounding['sample'] == 'example.heic' and
            rounding['reference_sha256'] == next(r['rgb_sha256'] for r in rgb if r['path'] == PUBLIC[0][1]) and
            int(rounding['channels']) == 1280*854*3 and 0 <= int(rounding['changed']) <= 1280*854*3 and
            0 <= int(rounding['max_abs']) <= 1, 'unexpected rounding control')
    return {'native': [summary], 'quality': quality, 'rgb8': rgb, 'rounding': [rounding]}


def verify_rgb(arch, rows):
    expected = {(src, name, str(n)) for src, name in PUBLIC for n in (1, 2)}
    digests = {(r['source'], r['path']): r for r in read(DOCS/'c-read.csv')}
    for r in rows:
        key = r['source'], r['path'], r['cpus']
        require(key in expected, f'duplicate or unexpected timing {key}')
        expected.remove(key)
        original = digests[key[:2]]
        require(r['arch'] == arch and r['codec'] == original['set'] and
                r['rgb_sha256'] == original['original_sha256'] == original['rust_sha256'] and
                f"{r['width']}x{r['height']}" == original['original_decoded'], f'wrong platform or RGB {key}')
        for stack in ('original', 'rust'):
            require(0 < float(r[stack+'_median_ns']) < 10**12 and
                    0 < int(r[stack+'_peak_kib']) < 10**9, 'invalid timing or RSS')
    require(not expected, 'missing timings')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path, help='contains reports-aarch64 and reports-x86_64 from one successful run')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    reports = [report(arch, args.root/('reports-'+arch)) for arch in ARCHES]
    args.output.mkdir(parents=True, exist_ok=True)
    for name in reports[0]:
        rows = [r for item in reports for r in item[name]]
        with (args.output/f'p13-{name}.csv').open('w', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(rows)
        print(name, len(rows))


if __name__ == '__main__':
    main()
