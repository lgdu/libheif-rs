#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Untimed check that linear RGB16 actually preserves intensities above SDR white."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryFile
import numpy as np


def main():
    base = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', type=Path, default=base.parents[2]/'libde265-rs/target/de265/lib')
    parser.add_argument('--pixels', type=Path, required=True)
    parser.add_argument('photos', nargs='+', type=Path)
    args = parser.parse_args()
    env = dict(os.environ, LD_LIBRARY_PATH=str(args.sdk.resolve()), LD_BIND_NOW='1')
    for key in ['LD_PRELOAD','LD_AUDIT']:
        env.pop(key, None)
    with args.pixels.open() as f:
        rows = list(csv.DictReader(f))
    writer = csv.writer(sys.stdout)
    writer.writerow(['name', 'pixels', 'above_white', 'max_code', 'peak_relative_white'])
    for photo, row in zip(args.photos, rows, strict=True):
        if row['verified'] != 'True':
            raise ValueError('use only a fully verified cohort')
        count = int(row['width']) * int(row['height'])
        h = float(row['headroom'])
        with photo.open('rb') as f, TemporaryFile() as pixels:
            subprocess.run([base/'bin/rust','1','hdr'],stdin=f,stdout=pixels,check=True,env=env)
            if pixels.tell() != 6*count:
                raise ValueError('unexpected HDR length')
            pixels.seek(0)
            maximum = bright = 0
            # Require more than half a quantization step above 1.0.
            threshold = int(65535 / h + .5)
            while data := pixels.read(6*65536):
                rgb = np.frombuffer(data, '<u2').reshape(-1,3)
                maximum = max(maximum,int(rgb.max()))
                bright += int(np.count_nonzero((rgb[:,0]>threshold) |
                                              (rgb[:,1]>threshold) | (rgb[:,2]>threshold)))
            writer.writerow([row['name'],count,bright,maximum,maximum*h/65535])
            sys.stdout.flush()


if __name__ == '__main__':
    main()
