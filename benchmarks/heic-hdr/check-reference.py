#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate the reference scanline implementation against direct pixel maths."""
import argparse
from pathlib import Path
import subprocess

import numpy as np


def decode(worker, path, workers, mode):
    with path.open('rb') as source:
        return subprocess.run([worker, str(workers), mode], stdin=source,
                              capture_output=True, check=True, timeout=90)


def verify(worker, path, workers):
    gray = decode(worker, path, workers, 'map')
    cols, rows, headroom = gray.stderr.split()
    width, height = int(cols) * 2, int(rows) * 2
    H = float(np.float32(headroom))
    gain = np.frombuffer(gray.stdout, np.uint8).reshape(height//2, width//2)
    result = decode(worker, path, workers, 'rgb')
    rgb = np.frombuffer(result.stdout, np.uint8).reshape(height, width, 3)
    computed = decode(worker, path, workers, 'hdr')
    hdr = np.frombuffer(computed.stdout, '<u2').reshape(height, width, 3)

    def samples(n):
        return np.unique(np.concatenate(([0, 1, 2, 3, n-4, n-3, n-2, n-1],
                                         np.linspace(0, n-1, 251).astype(int))))

    def weights(p, n):
        coordinate = np.clip((p + .5) / 2 - .5, 0, n-1)
        lo = np.floor(coordinate).astype(int)
        hi = np.ceil(coordinate).astype(int)
        return lo, hi, coordinate - lo

    y, x = np.ix_(samples(height), samples(width))
    x0, x1, u = weights(x, width//2)
    y0, y1, v = weights(y, height//2)
    top = (1-u) * gain[y0, x0] + u * gain[y0, x1]
    bottom = (1-u) * gain[y1, x0] + u * gain[y1, x1]
    g = (top * (1-v) + bottom * v) / 255
    lin_gain = np.where(g < .081, g/4.5, ((g + .099) / 1.099)**(1/.45))
    multiplier = np.float32((65535/H) * (1 + (H-1) * lin_gain))
    base = rgb[y, x] / 255.0
    linear = np.float32(np.where(base <= .04045, base/12.92,
                                 ((base+.055)/1.055)**2.4))
    expected = np.uint16(linear * multiplier[:, :, None] + np.float32(0.5))
    diff = np.abs(expected.astype(np.int32) - hdr[y, x].astype(np.int32))
    if diff.max() != 0:
        raise ValueError(f"max error {diff.max()}, {np.count_nonzero(diff)} samples differ")
    print(f"{width}x{height}, {workers} workers, {expected.size} channels equal", flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--worker', type=Path, default=Path(__file__).resolve().parent/'bin/reference')
    parser.add_argument('--threads', type=int, choices=[1,4], default=1)
    parser.add_argument('photos', type=Path, nargs='+')
    args = parser.parse_args()
    for file in args.photos:
        verify(args.worker, file, args.threads)
