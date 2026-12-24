#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check libheif-compatible code blending and a separate linear D65 compositor."""
import argparse
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from check import ORIGINAL, WORK, require, run
from native import save
from overlay import ASSOCIATIONS, verify

# Derive the reference transforms from the xy chromaticities instead of
# using the precomputed Rust RGB-to-RGB matrices.
CHROMATICITIES = {
    1: ((.640, .330), (.300, .600), (.150, .060)),
    12: ((.680, .320), (.265, .690), (.150, .060)),
    9: ((.708, .292), (.170, .797), (.131, .046)),
}
PAIRS = (((1, 13), (12, 13)), ((12, 13), (9, 8)),
         ((9, 16), (1, 13)), ((9, 18), (12, 13)))
BG = (5250, 23310, 48533, 32256)


def xyz(x, y):
    return [x/y, 1., (1-x-y)/y]


def matrix(primary):
    axes = np.array([xyz(x, y) for x, y in CHROMATICITIES[primary]]).T
    return axes * np.linalg.solve(axes, xyz(.3127, .3290))


def linear(rgb, trc):
    if trc == 13:
        return np.where(rgb <= .04045, rgb/12.92, ((rgb+.055)/1.055)**2.4)
    if trc == 16:
        p = rgb**(1/(78.84375))
        return (np.maximum(0., p-.8359375)/(18.8515625-18.6875*p))**(1/.1593017578125) * 10000/203
    if trc == 18:
        scene = np.where(rgb <= .5, rgb**2/3, (np.exp((rgb-.55991073)/.17883277)+.28466892)/12)
        y = scene @ np.array([.2627, .6780, .0593])
        return scene * (y**.2 * 1000/203)[..., None]
    require(trc == 8, 'unexpected transfer')
    return rgb


def read(folder, name, codec, bits):
    (folder/name).replace(folder/'image.heif')
    run(folder, [ORIGINAL, 'orientation', codec, '0', str(bits)])
    raw = folder/('planes.ref' if name == 'mask.heif' else 'rgb.ref')
    values = np.fromfile(raw, dtype='u1' if bits == 8 else '<u2')
    return values.reshape(64, 96, -1) / ((1 << bits)-1)


def compose(target, signals, layers):
    # Leave equal primaries unchanged. Solving Mx=M can perturb exact half codes.
    transforms = [np.eye(3) if target == p else np.linalg.solve(matrix(target), matrix(p))
                  for p, _ in signals]
    bg = np.array(BG) / 65535
    dest = np.empty((79, 117, 4))
    dest[..., :3] = (transforms[0] @ linear(bg[:3], signals[0][1])) * bg[3]
    dest[..., 3] = bg[3]
    for (rgb, alpha, x, y), transform, (_, trc) in zip(layers, transforms, signals):
        fg = linear(rgb, trc) @ transform.T
        # Clip both source and destination slices before source-over.
        sx, sy, dx, dy = max(-x, 0), max(-y, 0), max(x, 0), max(y, 0)
        w, h = min(96-sx, 117-dx), min(64-sy, 79-dy)
        src = np.s_[sy:sy+h, sx:sx+w]
        dst = dest[dy:dy+h, dx:dx+w]
        a = alpha[src]
        dst[..., :3] = fg[src]*a + dst[..., :3]*(1-a)
        dst[..., 3:] = a + dst[..., 3:]*(1-a)
    dest[..., :3] /= 4*dest[..., 3:]
    return np.floor(np.clip(dest, 0, 1)*65535+.5).astype('i4')


def compare(folder, codec, bits, mode, pair):
    run(folder, [WORK/'debug/grid-gamut', codec, str(bits), str(mode),
                 *(str(v) for signal in pair for v in signal)])
    graph = [1, 117, 79, 2, 2, 0, 0, 3, int(mode != 0), int(mode == 2)]
    verify(folder, codec, bits, graph, (117, 79), BG, [-9, 12, 35, -4])
    a, b, mask = [read(folder, name+'.heif', codec, bits)
                  for name in ('source0', 'source1', 'mask')]
    full = np.ones_like(mask)
    if mode == 2:
        b = np.clip(np.divide(b, mask, out=np.zeros_like(b), where=mask != 0), 0, 1)
    layers = [(a, full, -9, 12), (b, mask if mode else full, 35, -4)]
    for target in CHROMATICITIES:
        ref = compose(target, pair, layers)
        output = np.fromfile(folder/f'linear-{target}.rust', dtype='<u2').reshape(ref.shape)
        delta = np.abs(output-ref)
        require(delta.max() <= 1, f'linear RGBA16 error {delta.max()} at {np.unravel_index(delta.argmax(), delta.shape)}')
        yield dict(codec=codec, bits=bits, alpha=ASSOCIATIONS[mode],
                   bottom_primaries=pair[0][0], bottom_transfer=pair[0][1],
                   top_primaries=pair[1][0], top_transfer=pair[1][1],
                   target_primaries=target, headroom=4, rgb8_equal=True,
                   wide_equal=True if bits > 8 else '', threads_1_4_equal=True,
                   max_rgb16_error=int(delta[..., :3].max()), max_alpha16_error=int(delta[..., 3].max()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    rows = []
    for case in product(('heic', 'avif'), (8, 10, 12), range(3), PAIRS):
        with TemporaryDirectory() as temp:
            try:
                rows.extend(compare(Path(temp), *case))
            except Exception as e:
                raise ValueError(case) from e
    save(args.output, rows)
    print(f'{len(rows)//3} libheif overlays, {len(rows)} linear outputs, '
          f'max RGB error {max(r["max_rgb16_error"] for r in rows)}, '
          f'alpha {max(r["max_alpha16_error"] for r in rows)}')


if __name__ == '__main__':
    main()
