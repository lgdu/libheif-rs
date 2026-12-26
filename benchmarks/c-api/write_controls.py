#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit the two length-prefixed sets produced by write_controls.c."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path
from struct import unpack_from

from compare import ROOT, require
from metadata_cases import boxes

PROFILES = ('inherit', 'nclx', 'icc', 'both', 'hide-nclx', 'icc-only', 'null-options')


def files(path):
    data = path.read_bytes()
    while data:
        length, = unpack_from('=I', data)
        require(0 < length <= len(data) - 4, 'invalid record length')
        yield data[4:4+length]
        data = data[4+length:]


def components(file):
    top = dict(boxes(file))
    iprp = dict(boxes(top[b'meta'][4:]))[b'iprp']
    properties = list(boxes(dict(boxes(iprp))[b'ipco']))
    # Each fixture has one visible image with narrow property associations.
    ipma = dict(boxes(iprp))[b'ipma']
    require(ipma[:10] == bytes(7) + b'\x01\x00\x01' and len(ipma) == 11 + ipma[10],
            'unexpected item associations')
    values = []
    for entry in ipma[11:]:
        index = entry & 127
        require(1 <= index <= len(properties), 'invalid property number')
        values.append((*properties[index-1], bool(entry & 128)))
    return top[b'mdat'], sorted(values)


def compare(work):
    with (work/'original.controls').open() as stream:
        cases = [r for r in csv.reader(stream) if r[0] != 'orientation']
    require(len(cases) == 30, 'expected 30 colour and orientation controls')
    for case, a, b in zip(cases, files(work/'original.bin'), files(work/'rust.bin'), strict=True):
        codec, chroma, bits, mode, orientation = case[:5]
        media_a, properties_a = components(a)
        media_b, properties_b = components(b)
        require(properties_a == properties_b, f'property value or essential flag differs {case}')
        require(media_a == media_b and len(a) == len(b), f'packet or size differs {case}')
        yield dict(codec=codec, chroma={'0': 'mono', '2': '422', '3': '444'}[chroma],
                   bits=bits, profile=PROFILES[int(mode)], orientation=orientation,
                   decoded_nclx=case[-3], dimensions=case[-2], pixel_fnv64=case[-1],
                   original_bytes=len(a), rust_bytes=len(b), same_file=int(a == b),
                   properties='exact', mdat_sha256=sha256(media_a).hexdigest(),
                   original_sha256=sha256(a).hexdigest(), rust_sha256=sha256(b).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', required=True, type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = list(compare(args.work))
    path = args.work/'c-write-controls.csv'
    with path.open('w', newline='') as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    if args.check:
        # Encoder versions vary across machines. Check portable decoded data
        # against the baseline and compressed bytes within the same build.
        with (ROOT/'docs'/path.name).open() as stream:
            for ref, row in zip(csv.DictReader(stream), rows, strict=True):
                require(int(ref['same_file']) <= row['same_file'], f'file layout changed in {row}')
                for key in ('codec', 'chroma', 'bits', 'profile', 'orientation', 'decoded_nclx',
                            'dimensions', 'pixel_fnv64', 'properties'):
                    require(ref[key] == row[key], f'changed {key} in {row}')
    print(len(rows), 'exact lossless cases,', sum(r['same_file'] for r in rows), 'identical files')


if __name__ == '__main__':
    main()
