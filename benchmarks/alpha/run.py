#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare lossless mixed-depth alpha fixtures against libheif 1.23.7.

Build the reference first with benchmarks/libheif/build.sh. All media is
synthetic and temporary. The C API's premultiplied-alpha setter marks data
without changing it. Test arithmetic separately using independent integer
formulas on the packed libheif output, including the alpha-zero endpoint.
"""

import argparse
import csv
from itertools import product
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = ROOT / 'target' / 'alpha-oracle'
DEPTHS = (8, 10, 12)
SAMPLING = {'400': None, '420': (2, 2), '422': (2, 1), '444': (1, 1)}
N = 64 * 64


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


def convert(packed, bits, order, prem, expected_alpha):
    maximum = (1 << bits) - 1
    words = list(packed) if bits == 8 else list(struct.unpack(f'{order}{4*N}H', packed))
    if len(words) != 4*N or words[3::4] != expected_alpha or max(words) > maximum:
        raise ValueError('incorrect alpha scaling or out-of-range packed sample')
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
    modes = [('le', max(bits, 10), '<'), ('be', max(bits, 10), '>')]
    if bits == 8:
        modes.append(('rgba', 8, '<'))
    for name, output_depth, order in modes:
        ref = (folder/f'{name}.ref').read_bytes()
        equal(name, (folder/f'{name}.rust').read_bytes(), ref)
        coverage = [rescale(a, bits, output_depth) for a in matched]
        converted = convert(ref, output_depth, order, prem, coverage)
        equal(name+' association', (folder/f'{name}.converted').read_bytes(), converted)
    return dict(codec=codec, sampling=layout, color_bits=bits, alpha_bits=alpha,
                premultiplied=prem, pixels=N, alpha_codes=1 << alpha, wide_bits=max(bits, 10),
                native_equal=True, normalized_equal=True, flag_equal=True, setter_flag_only=True,
                rgba_le_equal=True, rgba_be_equal=True, rgba8_equal=True if bits == 8 else '',
                conversions_checked=len(modes), formula_equal=True)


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
                    '--offline', '--locked'], check=True, env=env)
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
    print(f"{len(rows)} files matched libheif, {sum(r['conversions_checked'] for r in rows)} "
          "association conversions matched independent arithmetic")


if __name__ == '__main__':
    main()
