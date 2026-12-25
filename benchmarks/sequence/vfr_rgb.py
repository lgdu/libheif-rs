#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reproduce tests/sequence_vfr_durations.cc#L197 for native and RGB output."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

from audio import ROOT, native, require, run, save


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    parser.add_argument('--encoder', type=Path, default=ROOT/'target/avif-iso/bin/official-original')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = []
    with TemporaryDirectory(dir=args.work) as folder:
        file = Path(folder)/'vfr.avif'
        file.write_bytes(run(args.encoder, '--vfr').stdout)
        require(file.stat().st_size > 0, 'libheif sequence encoder')
        for rgb in (False, True):
            original = run(args.work/'reference', 'frame-times', 'avif', file, int(rgb))
            scale, *durations = map(int, original.stdout.split())
            require(scale == 90000 and durations == [100, 250, 400], 'reference timing')
            for threads in (1, 4):
                info, frames = native(args.work, file, threads, rgb)
                require(info[:4] == (64, 64, 0, 0) and len(frames) == 3, 'frame count')
                for i, ([pixels], t, dt) in enumerate(frames):
                    require(t*scale == sum(durations[:i]) and dt*scale == durations[i], 'frame time')
                    if rgb:
                        require(pixels[3::4] == bytes([255])*4096, 'unexpected coverage')
                        pixels = bytes(x for j, x in enumerate(pixels) if j % 4 != 3)
                    require(len(pixels) == (12288 if rgb else 6144), 'frame layout')
                    rows.append(['rgb8' if rgb else 'native', threads, i, scale,
                                 int(t*scale), int(dt*scale), durations[i]])
    save(args, 'sequence-vfr-rgb.csv', 'output threads frame scale pts rust_ticks libheif_ticks', rows)


if __name__ == '__main__':
    main()
