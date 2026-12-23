#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Measure pixels above 203 cd/m² white in linear RGB16 or BT.2100 RGB10."""
import argparse
import csv
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryFile
import numpy as np
from run import SIGNALS, operation, output_signal


def bt2100_linear(encoded, transfer):
    """Recover RGB relative to 203 cd/m² white from normalized BT.2100."""
    if transfer == 16:
        q = encoded ** (32/2523)
        ratio = np.maximum(q - 3424/4096, 0) / (2413/128 - (2392/128)*q)
        return (10000/203) * ratio ** (16384/2610)
    if transfer == 18:
        # HLG OOTF for a 1000 cd/m² display, system gamma 1.2.
        scene = np.where(encoded <= .5, encoded**2/3,
                         (np.exp((encoded-.55991073)/.17883277)+.28466892)/12)
        y = scene @ np.array([.2627, .6780, .0593])
        return scene * ((1000/203)*y**.2)[..., None]
    raise ValueError('unknown signal')


def main():
    base = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--signal', choices=SIGNALS, help='require this output in pixels.csv')
    parser.add_argument('--sdk', type=Path, default=base.parents[2]/'libde265-rs/target/de265/lib')
    parser.add_argument('--pixels', type=Path, required=True)
    parser.add_argument('photos', nargs='+', type=Path)
    args = parser.parse_args()
    env = dict(os.environ, LD_LIBRARY_PATH=str(args.sdk.resolve()), LD_BIND_NOW='1')
    for key in ['LD_PRELOAD','LD_AUDIT']:
        env.pop(key, None)
    if os.environ.get('TURBO_DIR'):
        env['LD_LIBRARY_PATH'] += ':' + os.environ['TURBO_DIR']
    with args.pixels.open() as f:
        rows = list(csv.DictReader(f))
    writer = csv.writer(sys.stdout)
    writer.writerow(['name', 'pixels', 'above_white', 'max_code', 'peak_relative_white'])
    for photo, row in zip(args.photos, rows, strict=True):
        signal = output_signal(row, args.signal)
        op = operation('hdr', row['mode'], row.get('output_primaries') == 'Bt2020', signal)
        if row['verified'] != 'True':
            raise ValueError('use only a fully verified cohort')
        count = int(row['width']) * int(row['height'])
        h = 2**float(row['output_stops']) if row.get('output_stops') else float(row['headroom'])
        with photo.open('rb') as f, TemporaryFile() as pixels:
            subprocess.run([base/'bin/rust','1',op],stdin=f,stdout=pixels,check=True,env=env)
            if pixels.tell() != 6*count:
                raise ValueError('unexpected HDR length')
            pixels.seek(0)
            maximum = bright = 0
            peak = 0.
            # Keep the original linear threshold. HLG luminance depends
            # on all three channels, so evaluate encoded pixels in light.
            threshold = int(65535 / h + .5)
            while data := pixels.read(6*65536):
                rgb = np.frombuffer(data, '<u2').reshape(-1,3)
                maximum = max(maximum,int(rgb.max()))
                if signal == 'linear':
                    bright += int(np.count_nonzero(np.any(rgb > threshold, axis=1)))
                    peak = maximum*h/65535
                else:
                    if maximum > 1023:
                        raise ValueError('out-of-range RGB10')
                    linear = bt2100_linear(rgb/1023., SIGNALS[signal][0])
                    bright += int(np.count_nonzero(np.any(linear > 1., axis=1)))
                    peak = max(peak, float(linear.max()))
            writer.writerow([row['name'],count,bright,maximum,peak])
            sys.stdout.flush()


if __name__ == '__main__':
    main()
