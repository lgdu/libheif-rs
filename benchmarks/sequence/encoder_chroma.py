#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check encoder-side 420/422 conversion via reversible OpenJPEG in both libraries."""

import argparse
from collections import Counter
from hashlib import sha256
from itertools import product
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from interop import ROOT, require
from profiles import save


def plane_pattern(width, height, source, depth):
    count = width * height + 2 * ((width + 1) // 2) * ((height + 1) // 2 if source == 1 else height)
    size = 1 if depth == 8 else 2
    return b''.join(((193 * i + 17 * i * i + 41) % (1 << depth)).to_bytes(size, 'little')
                    for i in range(count))


def check_bottom_right(raw, reference, actual, width, height, depth):
    # libheif v1.23.7 chroma_sampling.cc:383 omits the final row when
    # copying the unpaired right column in 444 -> 422. Check every other
    # sample against the oracle. For the last Cb and Cr, check the 420
    # bilinear interpolation at the final (even, even) pixel independently.
    assert width % 2 == height % 2 == 1
    unit = 1 if depth == 8 else 2
    cw, ch = (width + 1) // 2, (height + 1) // 2
    area = width * height

    def sample(data, i):
        return int.from_bytes(data[i * unit:(i + 1) * unit], 'little')

    start = 0
    for plane in (1, 2):
        last = area + plane * cw * ch - 1
        corner = (9 * sample(raw, last) + 3 * sample(raw, last - 1)
                  + 3 * sample(raw, last - cw) + sample(raw, last - cw - 1) + 8) // 16
        end = area + plane * cw * height - 1
        require(sample(actual, end) == corner, (depth, plane, 'Rust corner', corner, sample(actual, end)))
        require(actual[start:end * unit] == reference[start:end * unit], (depth, plane, 'defined samples'))
        start = (end + 1) * unit
    require(start == len(reference) == len(actual), 'chroma plane extent')


def compare(work, tmp, size, source, depth, matrix, full, preferred, pattern='ramp'):
    width, height = size
    target = 3 - source
    reference = work / 'j2k-parameters-reference'
    worker = work / 'parameter-worker'
    details = [width, height, source, depth, matrix, full, preferred]

    def run(*args):
        proc = subprocess.run(list(map(str, args)), cwd=tmp, capture_output=True, text=True, timeout=30)
        require(proc.returncode == 0, (details, args[0], proc.stderr[-600:]))
        return proc.stdout.strip()

    run(reference, 'encode', 'still', 'j2k', width, height, source, depth, 'parameters', 'ref.heif',
        'chroma', '420' if target == 1 else '422', '--matrix', matrix, '--full-range', full,
        '--preferred-chroma', preferred)
    a, b, packet, pixels, y_ref, y_rs = run(worker, 'openjpeg', 'chroma', *details).split()
    run(reference, 'decode', 'still', 'openjpeg', 'rust.heif', 'decoded')
    data = (tmp / 'decoded').read_bytes()
    require(struct.unpack('<5I', data[:20]) == (width, height, target, depth, 0), details)
    expected = (tmp / 'ref.yuv').read_bytes()
    actual = (tmp / 'rust.yuv').read_bytes()
    require(data[20:] == actual, (details, 'libheif decoding Rust'))
    require((expected == actual) == (pixels == 'true'), details)
    edge = source == 1 and width % 2 and preferred
    if edge:
        check_bottom_right((tmp / 'raw').read_bytes(), expected, actual, width, height, depth)
    if preferred:
        require(y_ref == y_rs == 'true', (details, 'preferred path changed luma'))
    if pattern == 'rounding':
        yuv = (2344, 725, 376) if matrix == 2 else (2345, 725, 375)
        require([struct.unpack_from('<H', actual, i * width * height)[0] for i in (0, 2, 3)]
                == list(yuv), (details, 'rounding'))
    if not edge and (packet != 'true' or pixels != 'true'):
        # Locate the first unequal sample without dumping the planar images.
        first = next((i for i, (x, y) in enumerate(zip(expected, actual)) if x != y), None)
        print('mismatch', details, first, a, b, flush=True)
    return [width, height, '420' if source == 1 else '422', '420' if target == 1 else '422',
            depth, matrix, full, preferred, a, b, packet, pixels, y_ref, y_rs,
            pattern, 'corner-checked' if edge else 'exact',
            sha256(expected).hexdigest(), sha256(actual).hexdigest()]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/parameters')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    rows = []
    with TemporaryDirectory(dir=work) as folder:
        tmp = Path(folder)
        for size, src, depth in product([(64, 40), (65, 35)], [1, 2], [8, 10, 12]):
            (tmp / 'raw').write_bytes(plane_pattern(*size, src, depth))
            for matrix, full, preferred in product([1, 2, 4, 5, 6, 7, 9], range(2), range(2)):
                rows.append(compare(work, tmp, size, src, depth, matrix, full, preferred))
        # A rounding boundary distinguishes reading an unspecified input
        # matrix from blindly substituting BT.601 on both conversion steps.
        pixels = 64 * 40
        (tmp / 'raw').write_bytes(b''.join(struct.pack('<H', value) * count for value, count in
                                           [(1900, pixels), (0, pixels // 4), (102, pixels // 4)]))
        for matrix in (2, 6):
            rows.append(compare(work, tmp, (64, 40), 1, 12, matrix, 1, 0, 'rounding'))
    save(work, 'encoder-chroma',
         'width height input output depth matrix full_range preferred_only libheif_bytes rust_bytes '
         'packet_equal planes_equal libheif_preserves_y rust_preserves_y pattern check libheif_planes_sha256 rust_planes_sha256',
         rows, args.check)
    print('encoder conversions', len(rows), Counter((r[10], r[11]) for r in rows))
    require(all(r[10:12] == ['true', 'true'] or r[15] == 'corner-checked' for r in rows), 'chroma mismatch')


if __name__ == '__main__':
    main()
