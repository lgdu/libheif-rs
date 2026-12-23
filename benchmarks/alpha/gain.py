#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check transparent Rust gain-map encodes with libheif 1.23.7 + a scalar compositor."""

import argparse
import csv
import hashlib
from itertools import product
import math
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from run import DEPTHS, TARGET, convert, equal, nearest, pack

PIXELS = 128 * 64


def hdr_code(signal, transfer):
    """Reference PQ/HLG encoding of an achromatic BT.2020 sample, white at 203 nits."""
    nits = signal * 4 / 65535 * 203
    if transfer == 'pq':
        p = (nits / 10000) ** (2610 / 16384)
        value = ((3424 / 4096 + 2413 / 128 * p) / (1 + 2392 / 128 * p)) ** (2523 / 32)
    else:
        s = (nits / 1000) ** (1 / 1.2)
        value = math.sqrt(3*s) if s <= 1/12 else 0.17883277*math.log(12*s-0.28466892)+0.55991073
    return round(1023 * value)


def base_pixels(transfer, opacity, maximum, prem):
    """Check actual association before gain application, independent of the prem flag."""
    def associate(code, alpha):
        return round(code * alpha / maximum) if prem else code

    if transfer == 'sdr':
        return bytes(associate(c, a) for a in opacity for c in (170, 92, 45))
    # Association happens on RGB10 codes, before converting to studio-range Y10.
    codes = [hdr_code(8192 + i * 1024, transfer) for i in range(32)]
    return pack([64 + round(876 * associate(codes[i % 32], a) / 1023)
                 for i, a in enumerate(opacity)], 10)


def verify(work, folder, codec, transfer, depth, mode, channels):
    subprocess.run([work/'debug/gain-alpha', codec, transfer, str(depth), mode, str(channels)],
                   cwd=folder, check=True, timeout=60)
    original = work/'bin'/('decode-heic' if codec == 'heic' else 'decode-original')
    hdr = transfer != 'sdr'
    prem = mode == 'prem'
    bits = 10 if hdr else 8
    width, height = (64, 32) if channels == 1 else (54, 27)
    curve = {'sdr': 13, 'pq': 16, 'hlg': 18}[transfer]
    info = [128, 64, width, height, channels, 9 if hdr else 1, curve, 2*hdr, 2*(not hdr), 1]
    for c in range(channels):
        info.extend([0, 1+c/4, 1, 1/64, 0])
    info.extend([bits, depth, int(prem)])
    maximum = (1 << depth) - 1
    opacity = [i & maximum for i in range(PIXELS)]
    coverage = nearest(opacity, depth, 16)
    gain = bytes((i * 29 + 31) & 255 for i in range(width*height*channels))
    base = base_pixels(transfer, opacity, maximum, prem)
    rows = []
    first = None
    for threads in (1, 4):
        with (folder/'source.heif').open('rb') as source:
            result = subprocess.run([original, str(threads), 'display-verify-alpha'],
                                    stdin=source, capture_output=True, timeout=60)
        if result.returncode:
            raise ValueError(result.stderr.decode(errors='replace'))
        equal('profiles, gain metadata and alpha association', list(map(float, result.stderr.split())), info)
        data = result.stdout
        equal('raw gain', data[:len(gain)], gain)
        equal('RGB8 or Y10 base', data[len(gain):-PIXELS*8], base)
        straight = data[-PIXELS*8:]
        if first is not None:
            equal('thread-independent reference', straight, first)
        first = straight
        words = struct.unpack(f'<{PIXELS*4}H', straight)
        # The full-range 16-bit scale is injective over each native alpha ramp.
        equal('alpha', list(words[3::4]), coverage)
        for i, a in enumerate(coverage):
            if a == 0 and (not any(words[4*i:4*i+3])) != prem:
                raise ValueError('wrong colour at zero coverage')
            if a == 65535 and not any(words[4*i:4*i+3]):
                raise ValueError('unexpected black at full coverage')
        associated = convert(words, 16, '<', False)
        for output, reference in [('straight', straight), ('prem', associated)]:
            actual = (folder/f'{output}-{threads}').read_bytes()
            equal(f'{output} linear RGBA16 ({threads} threads)', actual, reference)
            rows.append(dict(codec=codec, transfer=transfer, color_bits=bits, alpha_bits=depth,
                             input=mode, base_tiles=2 if not hdr and channels == 3 else 1,
                             gain_channels=channels, gain_width=width, gain_height=height,
                             threads=threads, output=output, pixels=PIXELS, native_alpha_equal=True,
                             flag_equal=True, metadata_equal=True, base_equal=True, gain_equal=True,
                             rgba16_equal=True, rgba16_sha256=hashlib.sha256(actual).hexdigest()))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    work = args.work.resolve()
    rows = []
    for case in product(('heic', 'avif'), ('sdr', 'pq', 'hlg'), DEPTHS, ('straight', 'prem'), (1, 3)):
        try:
            with TemporaryDirectory(dir=work) as folder:
                rows.extend(verify(work, Path(folder), *case))
        except Exception as error:
            raise RuntimeError(f'failed {case}') from error
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open('w', newline='', encoding='utf-8') as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    print(f'{len(rows)} transparent gain-map RGBA16 comparisons passed')


if __name__ == '__main__':
    main()
