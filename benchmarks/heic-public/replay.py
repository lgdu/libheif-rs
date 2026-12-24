#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare HEIC primary images against libheif, keeping controls separate."""
import argparse
from collections import Counter
import csv
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from corpus import ROOT, SOURCES, WORK, manifest, prepare, require

BASELINE = ROOT / 'docs/heic-public.csv'


def invoke(worker, path, threads, mode, dest=None):
    result = subprocess.run([WORK/'bin'/worker, path, str(threads), mode],
                            stdout=dest or subprocess.PIPE, stderr=subprocess.PIPE, timeout=120)
    error = result.stderr.decode(errors='replace').strip()
    require(result.returncode in (0, 1),
            f'{worker} failed on {path.name}/{mode} (status {result.returncode}): {error}')
    if result.returncode:
        require(error, f'{worker} rejected {path.name} without a diagnostic')
        return None, error
    return (result.stdout if dest is None else True), ''


def inspect(worker, path):
    raw, error = invoke(worker, path, 1, 'info')
    if raw is None:
        return None, error
    info = tuple(map(int, raw.split()))
    w, h, bits, alpha, count, grid = info
    require(0 < w*h <= 142_606_336 and min(w, h, count) > 0 and bits in (8, 10, 12)
            and alpha in (0, 1) and grid in (0, 1), f'invalid info on {path.name}: {info}')
    return info, ''


def delta(first, second, wide, skip=0):
    """Count unequal channel samples in bounded chunks, including high bytes."""
    total = peak = 0
    with first.open('rb') as a, second.open('rb') as b:
        a.seek(skip)
        b.seek(skip)
        while True:
            left, right = a.read(1 << 20), b.read(1 << 20)
            require(len(left) == len(right), 'length mismatch')
            if not left:
                return total, peak
            if left == right:
                continue
            if wide:
                left, right = memoryview(left).cast('H'), memoryview(right).cast('H')
            for x, y in zip(left, right):
                if x != y:
                    total += 1
                    peak = max(peak, abs(x-y))


def raster(worker, file, mode, layout, tmp):
    first = None
    for threads in (1, 4):
        output = tmp / f'{worker}-{threads}'
        with output.open('wb') as dest:
            ok, error = invoke(worker, file, threads, mode, dest)
        if ok:
            with output.open('rb') as f:
                header = f.readline(64)
            w, h, depth = map(int, header.split())
            wide = mode.startswith('wide')
            channels = 4 if mode in ('wide-alpha', 'rgba8') else 3
            require(header.endswith(b'\n') and min(w, h) > 0
                    and depth in ((10, 12) if wide else (8,))
                    and (not layout or (w, h) == layout[:2])
                    and output.stat().st_size == len(header) + w*h*channels*(2 if wide else 1),
                    f'{worker}: invalid {mode} layout {header!r} on {file.name}')
            current = (output, header, '')
        else:
            require(output.stat().st_size == 0, 'partial worker response')
            current = (None, None, error)
        if threads == 1:
            first = current
        else:
            require(bool(first[0]) == bool(ok), f'{worker}: thread-dependent status on {file.name}')
            if not ok and worker == 'rust':
                require(first[2] == error, f'{worker}: thread-dependent rejection on {file.name}')
            if ok:
                require(delta(first[0], output, False) == (0, 0),
                        f'{worker}: thread-dependent output on {file.name}')
            output.unlink()
    return first


def modes(info, category):
    if category != 'still':
        return ('rgb8',)
    require(info is not None, 'neither reader can determine the expected primary layout')
    return ('rgba8', 'wide-alpha') if info[3] else ('rgb8', 'wide')


def status(left, right):
    if left and right:
        return 'same' if left == right else 'different'
    if left:
        return 'reference-only'
    return 'rust-only' if right else 'rejected-both'


def compare(sample, file, directory):
    ref, ref_error = inspect('reference', file)
    rust, rust_error = inspect('rust', file)
    info = ref or rust
    for mode in modes(info, sample['category']):
        wide = mode.startswith('wide')
        with TemporaryDirectory(dir=directory) as tmp:
            original, layout, why_ref = raster('reference', file, mode, ref, Path(tmp))
            actual, other, why_rust = raster('rust', file, mode, rust, Path(tmp))
            changed = maximum = ''
            result = status(layout, other)
            if original and actual:
                if layout != other or ref != rust or not info:
                    result = 'layout-differs'
                else:
                    changed, maximum = delta(original, actual, wide, len(layout))
                    result = 'different' if changed else 'same'
            if result != 'same':
                print(sample['source'], file.name, mode, result, why_ref or ref_error,
                      why_rust or rust_error, file=sys.stderr, flush=True)
            w, h, depth, alpha, count, grid = info or ['']*6
            output = int((layout or other).split()[2]) if layout or other else ''
            yield dict(source=sample['source'], path=sample['path'], category=sample['category'],
                       width=w, height=h, bits=depth, alpha=alpha, images=count, grid=grid,
                       info=status(ref, rust), mode=mode, output_bits=output, result=result,
                       changed=changed, max_error=maximum, rust_error=why_rust,
                       threads_1_4_equal='True' if actual else '')


def check(rows, source, baseline=BASELINE):
    with baseline.open(newline='', encoding='utf-8') as stream:
        expected = [r for r in csv.DictReader(stream) if not source or r['source'] == source]
    require(len(rows) == len(expected), f'expected {len(expected)} results, got {len(rows)}')
    for row, wanted in zip(rows, expected):
        require({k: str(v) for k, v in row.items()} == wanted,
                f'baseline changed for {row["path"]}/{row["mode"]}: {row} vs {wanted}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=WORK/'data')
    parser.add_argument('--download', action='store_true', help='fetch missing public samples')
    parser.add_argument('--source', choices=SOURCES, help='only run this group')
    parser.add_argument('--output', type=Path, default=WORK/'results.csv')
    parser.add_argument('--check', action='store_true', help='compare all rows to docs/heic-public.csv')
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian host required')
    require(args.output.resolve() != BASELINE.resolve(), 'do not overwrite the baseline')
    rows = [r for r in manifest() if not args.source or r['source'] == args.source]
    inputs = prepare(rows, args.data, args.download)
    require(inputs, 'no samples selected')
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output.parent) as tmp:
        results = [r for sample, file in inputs for r in compare(sample, file, tmp)]
        if args.check:
            check(results, args.source)
        report = Path(tmp)/'results.csv'
        with report.open('w', encoding='utf-8', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=results[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(results)
        report.replace(args.output)
    print(f'{len(inputs)} files, {len(results)} checks, 1 and 4 threads')
    native = [r for r in results if r['category'] == 'still'
              and r['mode'].startswith('wide') == (r['bits'] > 8)]
    print(f"Source depth: {sum(r['result'] == 'same' for r in native)}/{len(native)} exact")
    if args.check:
        print('All rows match the recorded baseline, including known gaps.')
    for category, count in Counter((r['category'], r['mode'], r['result']) for r in results).items():
        print(*category, count)


if __name__ == '__main__':
    main()
