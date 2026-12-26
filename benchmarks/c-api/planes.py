#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Decode native and wide C outputs with one original-header executable."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
from dataclasses import dataclass
from hashlib import sha256
from itertools import product
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, cases, require


MODES = ['native', 'passthrough', 'explicit', 'native8', 'raw', 'rgb-be', 'rgb-le', 'rgba-be', 'rgba-le']
EXPLICIT = {'0/1': '420', '0/2': '422', '0/3': '444', '2/0': 'mono', '1/3': 'rgb-planar'}
SIDES = ('original', 'rust')
KEY = ['set', 'source', 'path']
COLUMNS = KEY + [f'{side}_{k}' for side in SIDES for k in ('preferred', 'native')] + [
    'explicit_request', *MODES, 'original_sha256', 'rust_sha256']
DETAIL = KEY + ['mode', 'request', 'result', 'differences', 'original', 'rust']


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


@dataclass
class Observation:
    text: str
    preferred: str
    status: str
    layout: str
    planes: dict

    @property
    def ok(self):
        return self.status == 'ok'


def parse(text):
    fields = text.split(',')
    pref = fields.pop(0)[5:] if fields[0].startswith('pref=') else ''
    require(fields, f'missing status: {text}')
    if pref:
        require(re.fullmatch(r'(?:error-)?\d+/\d+', pref), f'invalid preference: {text}')
    if fields[0] != 'ok':
        require(bool(pref) == (fields[0] == 'decode')
                and len(fields) == 3 and fields[0] in ('read', 'id', 'handle', 'decode')
                and int(fields[1]) > 0 and fields[2].isdigit(), f'invalid error: {text}')
        return Observation(text, pref, '/'.join(fields), '', {})
    require(pref and len(fields) >= 5 and re.fullmatch(r'\d+/\d+', fields[1])
            and re.fullmatch(r'\d+x\d+', fields[2]) and fields[3] in ('0', '1'), f'invalid image: {text}')
    planes = {}
    layout = fields[1:4]
    for field in fields[4:]:
        parts = field.split(':')
        require(re.fullmatch(r'(?:Y|Cb|Cr|R|G|B|Alpha|packed):\d+x\d+:\d+/\d+:[0-9a-f]{64}', field)
                and parts[0] not in planes, f'invalid plane record: {field}')
        planes[parts[0]] = parts[-1]
        layout.append(':'.join(parts[:-1]))
    return Observation(text, pref, 'ok', ' '.join(layout), planes)


class Provider:
    def __init__(self, args, side):
        self.client = args.work / 'client'
        self.library = getattr(args, side).absolute()
        self.identity = digest(self.client), digest(self.library)
        self.cache = args.work / '-'.join((side, *self.identity))
        self.cache.mkdir(exist_ok=True)
        self.reuse = args.resume or (args.reuse_original and side == 'original')
        self.env = dict(os.environ, LD_BIND_NOW='1')
        self.env['LD_LIBRARY_PATH'] = os.pathsep.join(
            filter(None, (str(self.library.parent), self.env.get('LD_LIBRARY_PATH'))))

        self.stamps = self.modifications()

    def modifications(self):
        return self.client.stat().st_mtime_ns, self.library.stat().st_mtime_ns

    def check(self):
        require(self.identity == (digest(self.client), digest(self.library)),
                'client or library changed during run')

    def read(self, path, checksum, request):
        saved = self.cache / f'{checksum}-{request}'
        if self.reuse and saved.is_file():
            return parse(saved.read_text().strip())
        result = subprocess.run([self.client, self.library, path, 'borrow', request], env=self.env,
                                capture_output=True, text=True, timeout=180)
        require(result.returncode == 0, f'{path} {request} exit {result.returncode} {result.stderr[-500:]}')
        require(self.stamps == self.modifications(), 'client or library replaced during decode')
        observation = parse(result.stdout.strip())
        # Parallel manifest rows may have identical input bytes.
        temp = saved.with_suffix(f'.{os.getpid()}-{id(observation)}.tmp')
        temp.write_text(observation.text + '\n')
        temp.replace(saved)
        return observation


def verdict(a, b):
    diff = [name for name in ('preferred', 'status', 'layout') if getattr(a, name) != getattr(b, name)]
    planes = sorted(k for k in a.planes.keys() | b.planes.keys() if a.planes.get(k) != b.planes.get(k))
    if not a.ok or not b.ok:
        status = 'only-original' if a.ok else 'only-rust' if b.ok else 'both-rejected'
    elif planes:
        status = 'pixels'
    else:
        status = 'metadata' if diff else 'exact'
    return status, ' '.join(diff + planes)


def decode(args, providers, key, path, checksum):
    require(digest(path) == checksum, f'fixture digest {path}')
    row = dict(zip(KEY, key, strict=True))
    hashes = {k: sha256() for k in providers}
    details = []
    # Use the same explicit request on both sides, even if the advertised
    # preferred format differs (e.g. matrix 0 with planar GBR in YCbCr).
    source = None
    if 'explicit' in args.modes:
        source = providers['original'].read(path, checksum, 'passthrough')
        if source.ok:
            row['explicit_request'] = EXPLICIT[source.layout.split()[0]]
    for mode in args.modes:
        if mode == 'explicit' and not row.get('explicit_request'):
            row[mode] = 'no-source'
            continue
        request = row['explicit_request'] if mode == 'explicit' else mode
        results = {}
        for side, lib in providers.items():
            if mode == 'passthrough' and source is not None and side == 'original':
                rec = source
            else:
                rec = lib.read(path, checksum, request)
            if mode == 'native':
                row[f'{side}_preferred'] = rec.preferred
                row[f'{side}_native'] = rec.layout if rec.ok else rec.status
            hashes[side].update(f'{request} {rec.text}\n'.encode())
            results[side] = rec
        a = results['original']
        if 'rust' in results:
            b = results['rust']
            row[mode], diff = verdict(a, b)
            details.append([*key, mode, request, row[mode], diff, a.text, b.text])
        else:
            details.append([*key, mode, request, '', '', a.text, ''])
    for side, h in hashes.items():
        row[f'{side}_sha256'] = h.hexdigest()
    return row, details


def run(args, providers, entry):
    kind, source, name, path, checksum = entry
    key = (kind, source, name)
    if path is not None:
        return decode(args, providers, key, path, checksum)
    with TemporaryDirectory(dir=args.work) as folder:
        command = [args.gain_alpha.resolve(), source, *name.split('/'), '1']
        subprocess.run(command, cwd=folder, check=True, timeout=60, capture_output=True)
        path = Path(folder) / 'source.heif'
        return decode(args, providers, key, path, digest(path))


def write(args, name, columns, rows):
    output = args.work / name
    golden = ROOT / 'docs' / name
    require(output.resolve() != golden.resolve(), 'do not overwrite the baseline')
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(columns)
        writer.writerows(rows)
    if args.check and columns == COLUMNS:
        require(output.read_bytes() == golden.read_bytes(), f'{name} changed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--heic', type=Path, default=TARGET / 'heic-public/data')
    parser.add_argument('--avif', type=Path, default=TARGET / 'avif-iso/official')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path)
    parser.add_argument('--gain-alpha', type=Path, help='gain-alpha binary from benchmarks/alpha')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--reuse-original', action='store_true', help='reuse matching original records when present')
    parser.add_argument('--resume', action='store_true', help='reuse matching records for both libraries')
    parser.add_argument('--jobs', type=int, default=1)
    parser.add_argument('--match', type=re.compile, help='select set/source/path by regex')
    parser.add_argument('--modes', choices=MODES, nargs='+', default=MODES)
    args = parser.parse_args()
    require(args.jobs >= 1 and len(set(args.modes)) == len(args.modes), 'bad job count or duplicate mode')
    partial = args.match is not None or args.modes != MODES
    require(not args.check or (args.rust and not partial), '--check needs a full run with both libraries')
    if args.rust:
        require(not args.rust.samefile(args.original), 'expected two distinct libraries')
    providers = {side: Provider(args, side) for side in SIDES if getattr(args, side)}
    entries = list(cases(args))
    if args.gain_alpha:
        for codec, transfer, bits, mode in product(('heic', 'avif'), ('sdr', 'pq', 'hlg'),
                                                    ('8', '10', '12'), ('straight', 'prem')):
            entries.append(('synthetic', codec, f'{transfer}/{bits}/{mode}', None, None))
    if args.match:
        entries = [e for e in entries if args.match.search('/'.join(e[:3]))]
    require(entries, 'no matches')
    rows, details = [], []
    with ThreadPoolExecutor(max_workers=args.jobs) as executor:
        for row, observations in executor.map(lambda e: run(args, providers, e), entries):
            rows.append(row)
            details.extend(observations)
            if len(rows) % 25 == 0:
                print('processed', len(rows), '/', len(entries), flush=True)
    for lib in providers.values():
        lib.check()
    tag = 'partial' if partial else 'details' if args.rust else 'original'
    write(args, f'c-planes-{tag}.csv', DETAIL, details)
    if not args.rust:
        print('reference records', len(details))
        return
    for synthetic, name in [(False, 'c-planes.csv'), (True, 'c-planes-alpha.csv')]:
        group = [row for row in rows if (row['set'] == 'synthetic') == synthetic]
        if not group:
            continue
        for mode in args.modes:
            print(name, mode, Counter(row[mode] for row in group))
        if not partial:
            write(args, name, COLUMNS, [[row.get(k, '') for k in COLUMNS] for row in group])


if __name__ == '__main__':
    main()
