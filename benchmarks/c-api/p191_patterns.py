# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare every visible sample, keeping filtering and matrix changes separate."""
from collections import defaultdict
from hashlib import sha256


def read(path, expected=74 * 74 * 7):
    rows = {}
    with path.open('rb') as stream:
        for line in stream:
            *key, raw = line.rstrip().split(b',', 5)
            key = tuple(item.decode() for item in key)
            if key in rows or not raw:
                raise ValueError((path, key))
            rows[key] = raw
    if len(rows) != expected:
        raise ValueError(path)
    return rows


def category(src, dst):
    if src[0] == dst[0] == 0:
        if src[4:] != dst[4:]:
            return 'matrix+sampling' if src[1] != dst[1] else 'matrix'
        if src[1] != dst[1]:
            return 'sampling'
    if src[0] != dst[0]:
        return 'gray' if src[0] == 2 else 'rgb-yuv'
    return 'depth' if src[3] != dst[3] else 'layout'


def planes(values, dst):
    colorspace, chroma, alpha, depth, *_ = dst
    n = 96 if colorspace == 2 else {1: 144, 2: 192}.get(chroma, 288)
    if len(values) != n + 96 * alpha or min(values) < 0 or max(values) >= 1 << depth:
        raise ValueError((len(values), dst))
    if alpha and chroma >= 10:
        return [v for i, v in enumerate(values) if i % 4 != 3], values[3::4]
    return values[:n], values[n:]


def patterns(work, native_arm=False):
    common = read(work / 'original.csv')
    ours = read(work / 'rust.csv')
    for label in ('gradient', 'line'):
        reference, results = (read(work / label / f'{name}.csv') for name in ('original', 'rust'))
        if common.keys() != reference.keys() or common.keys() != results.keys():
            raise ValueError('Different color inventories')
        opaque = read(work / label / 'opaque.csv', 30 * 7)
        if not opaque.keys() <= common.keys():
            raise ValueError('Unexpected opaque test')
        totals, hashes = {}, defaultdict(sha256)
        for key, c in sorted(common.items()):
            a, b = reference[key], results[key]
            if (a == b'unsupported') != (c == b'unsupported') or b.split(b',')[0].isdigit() != ours[key].split(b',')[0].isdigit():
                raise ValueError(key)
            if a == b'unsupported':
                continue
            src, dst = [tuple(map(int, v.split(':'))) for v in key[-2:]]
            group = (category(src, dst), dst[3])
            row = totals.setdefault(group, dict(pattern=label, operation=group[0], bits=dst[3],
                                                 pairs=0, exact=0, preserved=0, samples=0, different=0,
                                                 max_delta=0, alpha_delta=0))
            hashes[group].update((','.join(key) + ',').encode() + a + b'|' + b + b'\n')
            row['pairs'] += 1
            row['exact'] += a == b
            row['preserved'] += key in opaque and opaque[key] != b
            row['samples'] += a.count(b',') + 1
            if a != b:
                (x, alpha), (y, mask) = [planes(list(map(int, raw.split(b','))), dst) for raw in (a, b)]
                if alpha != mask:
                    raise ValueError(f'Alpha differs: {key}')
                delta = [abs(u - v) for u, v in zip(x, y, strict=True)]
                row['different'] += sum(d != 0 for d in delta)
                row['max_delta'] = max(row['max_delta'], max(delta))
        for group in sorted(totals):
            row = dict(**totals[group], sha256=hashes[group].hexdigest())
            if row['pairs'] != row['exact'] or row['different']:
                # The primary oracle requires identical samples. Only the
                # separate GCC/ARM64 diagnostic permits single-code changes
                # on the affected 12-bit gradient paths. Always report them.
                if not (native_arm and label == 'gradient' and row['bits'] == 12
                        and row['operation'] in ('matrix', 'matrix+sampling', 'rgb-yuv')
                        and row['max_delta'] == 1):
                    raise ValueError(f'Pattern differs from libheif: {row}')
                print('Native ARM64 rounding', row)
            yield row
