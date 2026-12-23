#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read three pinned libavif vectors without including images in the tree."""
import argparse
import math
from pathlib import Path
import platform
import subprocess

from run import check, digest, write

# AOMediaCodec/libavif, tests/data at 5fe987bb5a79625e084b92675b7f4193a3ad815e
VECTORS = [
    ('hdr_gainmap_small', 200, 150, 10, '573a67fdd581f6e634da198a819cc92a071539dfb720c5d7dfdf02e4e87a0346'),
    ('hdr_gainmap', 400, 300, 10, '9bf9c6a7606951de07e4079cd63c2cfe379d95139cd99ab9142d8a6ee22d28c7'),
    ('sdr_gainmap_big', 800, 600, 8, 'b672cfd5ac792ae0a70f82b68ef7bab06c117e5d297624ec8afdf56af847c6b7'),
]


def read(program, path, mode):
    with path.open('rb') as f:
        result = subprocess.run([program, '1', mode], stdin=f, check=True,
                                capture_output=True, timeout=60)
    return result.stdout, result.stderr.split()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ('--work', '--data', '--output'):
        parser.add_argument(flag, type=Path, required=True)
    args = parser.parse_args()
    rows = []
    for name, w, h, depth, sha in VECTORS:
        file = args.data/f'seine_{name}_srgb.avif'
        check(digest(file) == sha, 'unexpected vector')
        for mode in ('meta', 'rgb', 'map', 'display-hdr'):
            (a, ea), (d, ed) = [read(args.work/'bin'/f'decode-{k}', file, mode)
                                 for k in ('original', 'rust')]
            if mode == 'meta':
                values = list(map(float, a.split()))
                check(len(values) == 24 and values[-1] == depth and
                      values == list(map(float, d.split())), 'metadata mismatch')
            else:
                size = {'rgb':400*300*(6 if depth == 10 else 3), 'map':w*h*3,
                        'display-hdr':400*300*6}[mode]
                check(len(a) == size and a == d, f'{name} {mode} mismatch')
            if mode == 'map':
                for info in (ea, ed):
                    check(len(info) == 3 and list(map(int, info[:2])) == [w, h] and
                          math.isclose(float(info[2]), 2**values[4], rel_tol=1e-6),
                          'unexpected gain dimensions or headroom')
        rows.append(dict(arch=platform.machine(), case=name, depth=depth, map_width=w,
                         map_height=h, metadata_equal=True, pixels_equal=True))
    write(args.output, rows)


if __name__ == '__main__':
    main()
