#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Local 8-bit HEIC Grid regression. Print aggregate counts only, keep no media."""
import argparse
from collections import Counter
from filecmp import cmp
from pathlib import Path
from tempfile import TemporaryDirectory

import check


def native(folder, worker, count):
    rust = check.run(folder, [worker, 'read', 'heic'])
    ref = check.run(folder, [check.ORIGINAL, 'native', 'heic', '0', '8'])
    check.require(rust == ref, 'native layout, sampling or IDs')
    cols, rows = map(int, rust[4:6])
    check.require(cols * rows == count, 'unexpected native tile count')
    names = ['planes', 'rgb']
    for y in range(rows):
        for x in range(cols):
            names.extend([f'{x}-{y}', f'{x}-{y}-visible'])
    for name in names:
        check.require(cmp(folder/(name+'.rust'), folder/(name+'.ref'), shallow=False),
                      f'{name} pixels differ')


def regression(photo, worker):
    # Bound temporary storage to a single representation of one file pair.
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder/'grid.heif').symlink_to(photo.resolve())
        row = check.compare(folder, 'heic', 'official', 'local', 'rgb', '', '', True)
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder/'grid.heif').symlink_to(photo.resolve())
        native(folder, worker, row['tiles'])
    return row['tiles']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('photos', type=Path, nargs='+')
    parser.add_argument('--bin', type=Path, default=check.WORK/'release')
    parser.add_argument('--reference', type=Path, default=check.ORIGINAL)
    args = parser.parse_args()
    check.RUST = args.bin.resolve()/'grid-check'
    check.ORIGINAL = args.reference.resolve()
    worker = args.bin.resolve()/'grid-native'
    counts = Counter()
    for n, photo in enumerate(args.photos, 1):
        count = regression(photo, worker)
        counts[count] += 1
        print(f'{n}/{len(args.photos)} RGB8 and native YUV matched', flush=True)
    print(f'{counts.total()} files, {sum(k*v for k,v in counts.items())} full and visible tiles matched')


if __name__ == '__main__':
    main()
