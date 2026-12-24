#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate independent still graphs, prem references and actual decoded depth planes."""
import argparse
from array import array
import csv
import io
from itertools import product
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory

from interop import DURATIONS, ROOT, require, run

BASELINE = ROOT / 'docs/sequence-auxiliary.csv'


def source(bits, alpha, depth, kind):
    """Changing luma with neutral chroma, a coverage ramp and unrelated depth."""
    peak = (1 << bits) - 1
    code = 'B' if bits == 8 else 'H'

    def picture(w, i, mask, z):
        count = w * 64
        a = array(code, ((j * 17 + i * 59) & peak for j in range(count)))
        y = array(code, ((j * 7 + i * 37 + j // w) & peak for j in range(count)))
        if mask == 2:
            y = array(code, ((x * v + peak // 2) // peak for x, v in zip(y, a)))
        chroma = array(code, [(peak + 1) // 2]) * (count // 4)
        parts = [y, chroma, chroma]
        if mask:
            parts.append(a)
        if z:
            parts.append(array(code, ((peak - j * 3 - i * 11) & peak for j in range(count))))
        return parts

    def raw(planes):
        return b''.join(p.tobytes() for p in planes)

    planes = picture(128, 19, 2 if 'prem' in kind else int('alpha' in kind), False)
    still = raw(planes)
    tiles = bytearray()
    for x in (0, 1):
        for c, plane in enumerate(planes):
            width = 32 if c in (1, 2) else 64
            for j in range(x * width, len(plane), 2 * width):
                tiles.extend(plane[j:j+width].tobytes())
    movie = b''.join(struct.pack('<I', dt) + raw(picture(64, i, alpha, depth))
                     for i, dt in enumerate(DURATIONS))
    return still, bytes(tiles), movie


def cases():
    for codec, bits in product(('heic', 'avif'), (8, 10, 12)):
        for kind in ('alpha', 'prem', 'grid', 'grid-alpha', 'grid-prem', 'iden'):
            for alpha, depth in [(2, 0), (0, 1), (2, 1)]:
                yield codec, bits, kind, 'rust', alpha, depth
            if kind in ('alpha', 'prem', 'grid', 'grid-alpha'):
                for alpha in (1, 2):
                    yield codec, bits, kind, 'reference', alpha, 0
        yield codec, bits, 'prem', 'reference-retag', 0, 1
        if bits == 8:
            for writer in ('rust', 'reference'):
                yield codec, bits, 'iovl', writer, 2, int(writer == 'rust')


def depth_fixture(file, codec):
    # The public API cannot create auxv directly. Use its lossless automatic
    # Alpha encoder for the supplied depth samples, then change ONLY the
    # track's auxi URN, keeping its length, auxl, samples and timing unchanged.
    data = file.read_bytes()
    prefix = b'auxi' + bytes(4)
    if codec == 'avif':
        old = prefix + b'urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0'
        new = old[:-6] + b'depth\0'
    else:
        old = prefix + b'urn:mpeg:hevc:2015:auxid:1\0'
        new = old[:-2] + b'2\0'
    require(data.count(old) == 1 and len(old) == len(new), 'expected unique fixed-size auxi')
    file.write_bytes(data.replace(old, new))


def check(work, folder, codec, bits, kind, writer, alpha, depth):
    file = folder / f'clip.{codec}'
    poster, tiles, movie = source(bits, alpha, depth, kind)
    params = [codec, file, bits, alpha, depth, kind]
    header = tiles if writer == 'reference' and kind.startswith('grid') else poster
    if writer == 'reference-retag':
        run(work / 'reference', 'aux-write', codec, file, bits, 1, 0, kind, 1, data=header+movie)
        depth_fixture(file, codec)
    else:
        run(work / writer, 'aux-write', *params, 1, data=header+movie)
    if kind == 'iovl':
        # 16 black pixels of background at left, clip the right edge.
        poster = b''.join(bytes(48) + bytes(p for y in poster[i:i+112] for p in (y, y, y))
                          for i in range(0, 128*64, 128))
    decoded = None
    for reader, threads in product(('rust', 'reference'), (1, 4)):
        result = run(work / reader, 'aux-read', *params, threads)
        where = f'{reader} {threads} threads'
        require(result.stdout[:len(poster)] == poster, f'{where} cover')
        samples = result.stdout[len(poster):]
        require(len(samples) == len(movie), f'{where} movie length')
        require(decoded is None or samples == decoded, f'{where} movie differs')
        decoded = samples
        if reader == 'reference':
            flags = [line for line in result.stderr.splitlines() if line.startswith(b'frame-prem=')]
            require(flags == [b'frame-prem=0'] * len(DURATIONS), 'libheif frame association changed')
    changed = [i for i, (x,y) in enumerate(zip(movie, decoded)) if x != y]
    # Retain the source mismatch separately from reader agreement.
    if changed:
        require(codec == 'heic' and writer.startswith('reference'), 'unexpected encoder difference')
        # Both known differences are in the automatic monochrome track.
        # Validate locations as (frame, sample) and the second CTU setting.
        step = 1 if bits == 8 else 2
        positions = set()
        for byte in changed:
            frame, pos = divmod(byte, 4 + 10240 * step)
            positions.add((frame, (pos - 4) // step - 6144))
        if writer == 'reference-retag' and bits == 8:
            expected = {(7, j) for j in range(60, 64)}
        elif writer == 'reference' and bits == 10:
            expected = {(5, j) for j in range(4093, 4096)}
            expected.update((6, j) for j in (4029, 4030, 4031, 4090, 4091, 4093, 4094, 4095))
        else:
            raise ValueError('unexpected auxiliary differences')
        require(positions == expected, f'unexpected source differences {sorted(positions)}')
        if kind == 'prem':
            run(work / 'reference', 'aux-ctu', codec, file, bits, alpha or 1, 0, kind, 1,
                data=header+movie)
            if depth:
                depth_fixture(file, codec)
            require(run(work / 'rust', 'aux-read', *params, 1).stdout == poster+decoded,
                    'reference CTU control changed')
    return (codec, writer, bits, kind, ('absent', 'straight', 'premultiplied')[alpha], depth,
            len(DURATIONS), sum(DURATIONS), 'exact', 'exact', 'exact' if depth else '',
            'exact' if alpha == 2 else '', int(alpha == 2), 0, 4 * len(DURATIONS), len(changed))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian comparison worker required')
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow(('codec', 'writer', 'bits', 'cover', 'alpha', 'depth', 'frames', 'duration_ms',
                    'cover_pixels', 'movie_pixels_and_timing', 'depth_pixels', 'prem_reference',
                    'rust_frame_prem', 'libheif_frame_prem', 'rust_seeks', 'changed_source_bytes'))
    with TemporaryDirectory(dir=args.work) as tmp:
        for codec in ('heic', 'avif'):
            r = run(args.work/'reference', 'aux-write', codec, Path(tmp)/'probe', 8, 0, 1, 'alpha', 1)
            require(r.stdout == b'auxv unsupported\n', 'auxv probe')
        for i, case in enumerate(cases(), 1):
            try:
                table.writerow(check(args.work, Path(tmp), *case))
            except ValueError as e:
                raise ValueError(f'{case}: {e}') from e
            if i % 10 == 0:
                print(i, 'files checked', flush=True)
    data = output.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'auxiliary report changed')
    (args.work / BASELINE.name).write_bytes(data)
    print(i, 'files checked including retagged controls')


if __name__ == '__main__':
    main()
