#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read a diagnostic libheif build with the ARM64 CPU budgets on Linux x86-64."""
import argparse
import os
from pathlib import Path
from tempfile import TemporaryDirectory

from run import Bench, DEFAULT, check


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--sdk', type=Path, required=True)
    parser.add_argument('--phone', type=Path)
    parser.add_argument('--three', type=Path)
    args = parser.parse_args()
    args.rounds, args.checksums, args.verify_only = 0, None, True
    os.umask(0o077)
    with TemporaryDirectory(dir=args.work) as directory:
        bench = Bench(args)
        check(bench.arch == 'x86_64' and {0, 1} <= os.sched_getaffinity(0),
              'expected x86-64 with logical CPUs 0 and 1')
        bench.cpus = [[1], [0, 1]]
        bench.host.update(cpus=bench.cpus, warmups=0)
        bench.run(args, Path(directory))


if __name__ == '__main__':
    main()
