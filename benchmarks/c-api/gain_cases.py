#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the C item graph and the C++ base/gain decoder on the same ISO fixtures."""
import argparse
import csv
from itertools import product
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from catalog import run
from compare import LIB, ROOT, TARGET, require


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--gain-alpha', type=Path, default=TARGET / 'alpha-oracle/debug/gain-alpha')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(not args.rust.samefile(args.original), 'expected distinct providers')
    rows = []
    for case in product(('heic', 'avif'), ('sdr', 'pq', 'hlg'), ('8', '10', '12'),
                        ('straight', 'prem'), ('1', '3')):
        with TemporaryDirectory(dir=args.work) as folder:
            subprocess.run([args.gain_alpha.resolve(), *case], cwd=folder, check=True,
                           timeout=60, capture_output=True)
            reference, candidate = [run(args.work / 'consumer', lib.absolute(), Path(folder) / 'source.heif')
                                    for lib in (args.original, args.rust)]
        require(reference == candidate, f'{case}: {reference} != {candidate}')
        base, gain = reference
        size = '64x32' if case[-1] == '1' else '54x27'
        result = re.match(r' ISO=(\d+/\d+/\d+) tmap=0/0/([1-9]\d*)/([a-f0-9]+) (\d+x\d+)/[a-f0-9]+ ', gain)
        require(' main 128x64/' in base and result and result[4] == size, f'{case}: {reference}')
        # Pixel equality is checked within a run. Pin the metadata, not the
        # bitstream emitted by the machine's codec build.
        rows.append([*case, *result.groups(), 'exact'])
    output = args.work / 'c-gain-cases.csv'
    with output.open('w', newline='') as stream:
        table = csv.writer(stream, lineterminator='\n')
        table.writerow('codec transfer alpha_bits mode channels tmap_base_gain bytes fnv64 decoded result'.split())
        table.writerows(rows)
    if args.check:
        require(output.read_bytes() == (ROOT / 'docs' / output.name).read_bytes(), 'changed ISO cases')
    print(len(rows), 'ISO base and gain image pairs match')


if __name__ == '__main__':
    main()
