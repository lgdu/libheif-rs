#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare lossless mixed-depth alpha fixtures against libheif 1.23.7.

Build the reference first with benchmarks/libheif/build.sh. All media is
synthetic and temporary. Check Libheif byte-for-byte against the C API. For
Preserve, combine the native alpha ramp and libheif RGB at the new precision.
The C API's premultiplied-alpha setter marks data without changing it. Test
arithmetic separately on each policy's output, including alpha zero.
"""

import argparse
import csv
from itertools import product
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from typing import NamedTuple

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = ROOT / 'target' / 'alpha-oracle'
DEPTHS = (8, 10, 12)
SAMPLING = {'400': None, '420': (2, 2), '422': (2, 1), '444': (1, 1)}
N = 64 * 64


class AlphaComparison(NamedTuple):
    libheif_codes: int
    preserve_codes: int
    diff_pixels: int
    max_delta: int


def pack(values, bits, order='<'):
    return bytes(values) if bits == 8 else struct.pack(f'{order}{len(values)}H', *values)


def fixture(layout, bits, alpha, prem):
    """Visit every alpha code 16, 4 or 1 times. Include non-neutral chroma."""
    top = (1 << bits) - 1
    maximum = (1 << alpha) - 1
    opacity = [i & maximum for i in range(N)]
    y = [top // 4 + (i * 113 + 17) % (top // 2) for i in range(N)]
    if prem:
        y = [(luma * a + maximum // 2) // maximum for luma, a in zip(y, opacity)]
    if SAMPLING[layout]:
        dx, dy = SAMPLING[layout]
        for phase in (11, 23):
            for row in range(0, 64, dy):
                for col in range(0, 64, dx):
                    i = row * 64 + col
                    offset = ((i * phase + 3) % (top // 8)) - top // 16
                    # Coverage is monotone within a sampling block. Attenuate
                    # both chroma differences by its smallest coverage.
                    if prem:
                        offset = (offset * opacity[i] + maximum // 2) // maximum
                    y.append((1 << (bits - 1)) + offset)
    return pack(y, bits), pack(opacity, alpha), opacity


def rescale(value, src, dst):
    # libheif Op_adjust_alpha_bit_depth uses bit replication, not multiplication.
    if src >= dst:
        return value >> (src - dst)
    return int((f'{value:0{src}b}' * 2)[:dst], 2)


def nearest(values, src, dst):
    """Map full ranges with exact integer rounding, without intermediate depths."""
    if src == dst:
        return list(values)
    top, scale = (1 << src) - 1, (1 << dst) - 1
    return [(v * scale + top // 2) // top for v in values]


def convert(words, bits, order, prem):
    maximum = (1 << bits) - 1
    words = list(words)
    for i in range(0, len(words), 4):
        a = words[i+3]
        for j in range(i, i+3):
            if not a:
                words[j] = 0
                continue
            numerator, denominator = (maximum, a) if prem else (a, maximum)
            quotient, remainder = divmod(words[j] * numerator, denominator)
            words[j] = min(maximum, quotient + (2 * remainder >= denominator))
    return pack(words, bits, order)


def equal(name, actual, expected):
    if actual != expected:
        first = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b),
                     min(len(actual), len(expected)))
        raise ValueError(f'{name} mismatch at byte {first}, lengths {len(actual)}/{len(expected)}')


def check_layout(folder, name, order, bits, alpha, prem, opacity, matched):
    wide = name != 'rgba'
    src = max(bits, 10) if wide else 8
    dst = max(src, alpha) if wide else 8
    ref = (folder/f'{name}.ref').read_bytes()
    equal(name+' libheif', (folder/f'{name}.libheif').read_bytes(), ref)
    words = list(ref) if src == 8 else list(struct.unpack(f'{order}{4*N}H', ref))
    actual = words[3::4]
    if (len(words) != 4*N or max(words) >= 1 << src
            or actual != [rescale(a, bits, src) for a in matched]):
        raise ValueError('incorrect libheif alpha scaling or out-of-range packed sample')
    equal(name+' libheif association', (folder/f'{name}.libheif.converted').read_bytes(),
          convert(words, src, order, prem))

    # Place the two policies on one scale before counting changed pixels.
    # Only RGB from the packed reference contributes to the new expected
    # image. Alpha comes directly from the lossless native plane.
    expected = nearest(words, src, dst)
    direct = nearest(opacity, alpha, dst)
    deltas = [abs(a - b) for a, b in zip(expected[3::4], direct)]
    expected[3::4] = direct
    equal(name+' preserve', (folder/f'{name}.preserve').read_bytes(), pack(expected, dst, order))
    equal(name+' preserve association', (folder/f'{name}.preserve.converted').read_bytes(),
          convert(expected, dst, order, prem))
    comparison = AlphaComparison(len(set(actual)), len(set(direct)),
                                 sum(d != 0 for d in deltas), max(deltas))
    if wide and comparison.preserve_codes != 1 << alpha:
        raise ValueError('wide output lost native alpha levels')
    return comparison


def check(rust, original, env, folder, codec, layout, bits, alpha, prem):
    color, mask, opacity = fixture(layout, bits, alpha, prem)
    (folder/'color.in').write_bytes(color)
    (folder/'alpha.in').write_bytes(mask)
    args = [codec, str(bits), str(alpha), str(int(prem))]
    subprocess.run([rust, *args, layout], cwd=folder, env=env, check=True)
    subprocess.run([original, *args], cwd=folder, env=env, check=True)

    # The Rust worker independently checks owned, borrowed and caller-supplied
    # planes against the source. The original decode must preserve them too.
    equal('native YUV and alpha', (folder/'native.ref').read_bytes(), color + mask)
    matched = [rescale(a, alpha, bits) for a in opacity]
    equal('same-depth alpha buffer', (folder/'normalized.rust').read_bytes(), pack(matched, bits))
    layout_args = bits, alpha, prem, opacity, matched
    wide = check_layout(folder, 'le', '<', *layout_args)
    if check_layout(folder, 'be', '>', *layout_args) != wide:
        raise ValueError('alpha precision differs by byte order')
    rgba = check_layout(folder, 'rgba', '<', *layout_args) if bits == 8 else None
    count = 3 if rgba else 2
    # The original columns still describe the Libheif policy. Wide coverage
    # statistics count each pixel once, independent of storage byte order.
    return dict(codec=codec, sampling=layout, color_bits=bits, alpha_bits=alpha,
                premultiplied=prem, pixels=N, alpha_codes=1 << alpha, wide_bits=max(bits, 10),
                native_equal=True, normalized_equal=True, flag_equal=True, setter_flag_only=True,
                rgba_le_equal=True, rgba_be_equal=True, rgba8_equal=True if rgba else '',
                conversions_checked=count, formula_equal=True,
                preserve_wide_bits=max(bits, alpha, 10), preserve_le_equal=True, preserve_be_equal=True,
                preserve_rgba8_equal=True if rgba else '', preserve_conversions_checked=count,
                preserve_formula_equal=True, libheif_wide_alpha_codes=wide.libheif_codes,
                preserve_wide_alpha_codes=wide.preserve_codes, wide_alpha_diff_pixels=wide.diff_pixels,
                wide_alpha_max_delta=wide.max_delta, rgba8_alpha_diff_pixels=rgba.diff_pixels if rgba else '',
                rgba8_alpha_max_delta=rgba.max_delta if rgba else '')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--prefix', type=Path, default=ROOT/'target/libheif-bench/install',
                        help='libheif 1.23.7 prefix with include and lib directories')
    args = parser.parse_args()
    prefix = args.prefix.resolve()
    for installed in ('include/libheif/heif.h', 'lib/libheif.so'):
        if not (prefix/installed).is_file():
            parser.error(f'missing {prefix/installed}, see benchmarks/libheif/build.sh')
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [
        str(prefix/'lib'), env.get('LD_LIBRARY_PATH')]))
    subprocess.run(['cargo', 'build', '--manifest-path', HERE/'Cargo.toml', '--target-dir', TARGET,
                    '--offline', '--locked', '--bin', 'alpha-check'], check=True, env=env)
    rust = TARGET/'debug/alpha-check'
    original = TARGET/'reference'
    subprocess.run([env.get('CXX', 'c++'), '-std=c++17', '-Wall', '-Wextra',
                    '-I', prefix/'include', '-L', prefix/'lib', HERE/'reference.cc',
                    '-lheif', '-o', original], check=True, env=env)
    rows = []
    for case in product(('avif', 'heic'), SAMPLING, DEPTHS, DEPTHS, (False, True)):
        try:
            with TemporaryDirectory(dir=TARGET) as folder:
                rows.append(check(rust, original, env, Path(folder), *case))
        except Exception as error:
            raise RuntimeError(f'failed {case}') from error
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='', encoding='utf-8') as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    print(f"{len(rows)} files matched libheif and preserve expectations, "
          f"{sum(r['conversions_checked'] for r in rows)} association conversions per policy "
          "matched independent arithmetic")


if __name__ == '__main__':
    main()
