#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""One original-header C binary, two providers, fresh process per primary image."""

import argparse
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
BENCH = ROOT / 'benchmarks'
TARGET = ROOT / 'target'
LIB = TARGET / 'libheif-bench'
GOLDEN = ROOT / 'docs/c-read.csv'
KEY = 'set source path input'.split()
VALUES = 'stage error suberror id handle ispe luma chroma alpha premultiplied decoded out_premultiplied sha256'.split()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def cases(args):
    with (BENCH / 'heic-public/samples.csv').open() as stream:
        entries = list(csv.DictReader(stream))
    require(len(entries) == 106, 'HEIC manifest size')
    for entry in entries:
        source, name = entry['source'], entry['path']
        base = LIB / 'libheif-1.23.7' if source == 'libheif' else args.heic / source
        yield 'HEIC', source, name, base / name, entry['sha256']
    groups = json.loads((BENCH / 'avif-gain/official.json').read_text())
    require(sum(len(g['samples']) for g in groups.values()) == 251, 'AVIF manifest size')
    for source, group in groups.items():
        for name, digest in group['samples'].items():
            yield 'AVIF', source, name, args.avif / source / name, digest


def read(client, provider, path, mode):
    env = dict(os.environ)
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(provider.parent), env.get('LD_LIBRARY_PATH')]))
    env['LD_BIND_NOW'] = '1'
    output = subprocess.run([client, provider, path, mode], env=env, capture_output=True,
                            text=True, timeout=120)
    require(output.returncode == 0, f'{mode} {path} exit {output.returncode} {output.stderr[-500:]}')
    parts = output.stdout.strip().split(',')
    if parts[0] == 'ok':
        require(len(parts) == len(VALUES) - 2 and re.fullmatch('[0-9a-f]{64}', parts[-1]),
                f'invalid record {path}: {parts}')
        return ['ok', '', '', *parts[1:]]
    require(len(parts) == 3 and parts[0] in ('read', 'id', 'handle', 'decode') and int(parts[1]) > 0,
            f'invalid error {path}: {parts}')
    return parts + [''] * (len(VALUES) - 3)


def run(args, provider, name):
    client = args.work / 'client'
    provider = provider.absolute()
    require(provider.is_file(), str(provider))
    rows = []
    copies = 0
    for kind, source, key, path, digest in cases(args):
        require(sha256(path.read_bytes()).hexdigest() == digest, f'fixture digest {path}')
        values = read(client, provider, path, 'borrow')
        mode = 'borrow'
        if (source, key) in [('libheif', 'examples/example.heic'), ('heic.fyi', 'av1-image.avif')]:
            require(values[0] == 'ok' and read(client, provider, path, 'copy') == values,
                    f'copy vs borrow {path}')
            mode = 'borrow+copy'
            copies += 1
        rows.append([kind, source, key, mode, *values])
        if len(rows) % 50 == 0:
            print(name, len(rows), flush=True)
    require(copies == 2, 'missing input ownership controls')
    with (args.work / (name + '.csv')).open('w', newline='') as out:
        writer = csv.writer(out, lineterminator='\n')
        writer.writerow(KEY + VALUES)
        writer.writerows(rows)
    print(name, Counter(r[len(KEY)] for r in rows))


def compare(args):
    def load(name):
        with (args.work / (name + '.csv')).open() as stream:
            fields, *data = csv.reader(stream)
        require(fields == KEY + VALUES and len(data) == 357, 'bad worker data')
        return data

    rows = []
    for a, b in zip(load('original'), load('rust'), strict=True):
        key = a[:len(KEY)]
        require(key == b[:len(KEY)], 'manifest changed')
        a, b = a[len(KEY):], b[len(KEY):]
        diff = ' '.join(k for k, x, y in zip(VALUES, a, b, strict=True) if x != y)
        if a[0] != 'ok' or b[0] != 'ok':
            verdict = 'only-original' if a[0] == 'ok' else 'only-rust' if b[0] == 'ok' else 'both-rejected'
        elif a[-1] != b[-1]:
            verdict = 'pixels'
        else:
            verdict = 'metadata' if diff else 'exact'
        rows.append([*key, verdict, diff, *a, *b])
    output = args.work / GOLDEN.name
    require(output.resolve() != GOLDEN.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(KEY + ['result', 'differences'] +
                        [f'{side}_{k}' for side in ('original', 'rust') for k in VALUES])
        writer.writerows(rows)
    print(Counter((r[0], r[len(KEY)]) for r in rows))
    if args.check:
        require(output.read_bytes() == GOLDEN.read_bytes(), 'C API results changed')


def alpha_controls(args):
    """Use synthetic positives as the public files contain no premultiplied primaries."""
    rows = []
    cases = product(('heic', 'avif'), ('sdr', 'pq', 'hlg'), ('8', '10', '12'), ('straight', 'prem'))
    for codec, transfer, bits, mode in cases:
        with TemporaryDirectory(dir=args.work) as folder:
            command = [args.gain_alpha.resolve(), codec, transfer, bits, mode, '1']
            subprocess.run(command, cwd=folder, check=True, timeout=60, capture_output=True)
            source = Path(folder) / 'source.heif'
            original, rust = [read(args.work / 'client', lib.absolute(), source, 'borrow')
                              for lib in (args.original, args.rust)]
            label = f'{codec}/{transfer}/{bits}/{mode}'
            require(original == rust and original[0] == 'ok', f'alpha control differs: {label}')
            result = dict(zip(VALUES, rust, strict=True))
            prem = str(int(mode == 'prem'))
            require(result['alpha'] == '1' and result['premultiplied'] == result['out_premultiplied'] == prem
                    and result['decoded'] == '128x64', f'unexpected alpha flags or dimensions: {label}')
            rows.append([codec, transfer, bits, mode, result['luma'], prem, result['out_premultiplied'],
                         result['decoded'], result['sha256'], 'exact'])
    golden = GOLDEN.with_name('c-read-alpha.csv')
    output = args.work / golden.name
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow('codec transfer alpha_bits mode luma premultiplied out_premultiplied decoded '
                        'rgba8_sha256 result'.split())
        writer.writerows(rows)
    print(len(rows), 'synthetic RGBA8 comparisons including premultiplied primaries')
    if args.check:
        require(output.read_bytes() == golden.read_bytes(), 'C API alpha controls changed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--gain-alpha', type=Path, help='gain-alpha binary from benchmarks/alpha')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--reuse-original', action='store_true')
    args = parser.parse_args()
    if args.reuse_original or args.check or args.gain_alpha:
        require(args.rust, '--rust is required to compare results')
    if args.rust:
        require(not args.rust.samefile(args.original), 'expected two distinct libraries')
    client = sha256((args.work / 'client').read_bytes()).hexdigest()
    marker = args.work / 'original-client.sha256'
    if args.reuse_original:
        require(marker.read_text().strip() == client, 'rebuild both observations with the same client')
    else:
        run(args, args.original, 'original')
        marker.write_text(client + '\n')
    if args.rust:
        run(args, args.rust, 'rust')
        compare(args)
        if args.gain_alpha:
            alpha_controls(args)


if __name__ == '__main__':
    main()
