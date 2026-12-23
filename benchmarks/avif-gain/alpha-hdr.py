#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare associated and straight display rendering to libheif + independent math."""
import argparse
import hashlib
import itertools
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from run import DEFAULT, check, write


def read(worker, src, threads, mode):
    with src.open('rb') as f:
        result = subprocess.run([worker, str(threads), mode], stdin=f, capture_output=True, timeout=60)
    name = f'{src.name} {threads} {mode}'
    check(result.returncode == 0, name + ': ' + result.stderr.decode(errors='replace'))
    check(len(result.stdout) == 128*64*8, name+' unexpected RGBA16 length')
    return result.stdout, result.stderr


def expected_output(raw, depth, prem):
    """Use the fixture's ramp for coverage, independent of either decoder."""
    output = bytearray(len(raw))
    maximum = (1 << depth) - 1
    for i, (r, g, b, a) in enumerate(struct.iter_unpack('<4H', raw)):
        expected = round((i % (maximum+1)) * 65535 / maximum)
        check(a == expected, 'wrong alpha scale')
        if a == 0:
            check((r == g == b == 0) == prem, 'wrong colour at zero coverage')
        struct.pack_into('<4H', output, i*8, round(r*a/65535), round(g*a/65535),
                         round(b*a/65535), a)
    return output


def verify(work, folder):
    rows = []
    for transfer, depth, prem in itertools.product(('sdr', 'pq', 'hlg'), (8, 10, 12), (False, True)):
        name = 'prem' if prem else 'straight'
        src = folder/f'{transfer}-{depth}-{name}.avif'
        base = 8 if transfer == 'sdr' else 10
        first = None
        for threads in (1, 4):
            expected, info = read(work/'bin/decode-original', src, threads, 'display-native-alpha')
            check(tuple(map(int, info.split())) == (base, depth, int(prem)), 'native depth or prem')
            check(first is None or first == expected, 'thread-dependent reference')
            first = expected
            associated = expected_output(expected, depth, prem)
            for output, mode, reference in [('straight', 'display-rgba', expected),
                                            ('prem', 'display-rgba-prem', associated)]:
                actual, _ = read(work/'bin/decode-rust', src, threads, mode)
                check(actual == reference, f'{src.name} {threads} {mode} unequal pixels')
                rows.append(dict(transfer=transfer, color_bits=base, alpha_bits=depth,
                                 input=name, threads=threads, output=output, pixels=len(actual)//8,
                                 equal=True, rgba16_sha256=hashlib.sha256(actual).hexdigest()))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    with TemporaryDirectory() as temp:
        subprocess.run([args.work/'cargo/release/alpha-hdr-fixtures', temp], check=True)
        rows = verify(args.work, Path(temp))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    write(args.output, rows)
    print(f'{len(rows)} RGBA16 comparisons passed')


if __name__ == '__main__':
    main()
