#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""One set of upstream C and C++ binaries, two writers, two readers per output."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory

from author import inspect, records, run
from compare import LIB, ROOT, TARGET, require
from metadata_cases import boxes

CASES = ('single line full mono alpha steps reverse rotate reuse overlay default repeat wide '
         'rgba iden grid-overlay grid-iden graph gain gain3 gain-grid grid-gain apple '
         'cpp-full cpp-steps cpp-overlay cpp-gain nested').split()
ISO = {'gain', 'gain3', 'gain-grid', 'grid-gain', 'cpp-gain'}
FIELDS = ('codec case writer primary type size items grids overlays identities tiles iso '
          'decoded original_read rust_read comparison').split()


def digest(data):
    return sha256(data).hexdigest()


def pair(work, libs, folder, codec, case):
    writer = 'derived-cpp' if case.startswith('cpp-') else 'derived'
    outputs = []
    for side, lib in enumerate(libs):
        path = folder / f'{"rust" if side else "original"}-{case}.{codec}'
        control = run(work / writer, lib, codec, case, path)
        file = path.read_bytes()
        top = dict(boxes(file))
        meta = dict(boxes(top[b'meta'][4:]))
        primary = int.from_bytes(meta[b'pitm'][4:], 'big')
        require(primary == int(control), f'{path.name} primary {primary} != {control}')
        entries, refs, media = records(file)
        types = {key: entry[8:12] for key, entry in entries.items()}
        groups = {i: targets for tag, i, targets in refs if tag == b'dimg'}
        for k, targets in groups.items():
            require(all(t in entries and t != k for t in targets), 'broken image reference')
            if types[k] in (b'grid', b'iovl'):
                require(all(entries[t][3] & 1 for t in targets), 'canvas input not hidden')
        if case == 'reverse':
            require(groups[primary] == (5, 4, 3, 2), 'tile insertion order leaked into dimg')
        if case == 'repeat':
            require(groups[primary] == (1, 1), 'lost repeated overlay input')
        if case in ('iden', 'grid-iden'):
            require(any(types[k] == b'iden' and len(t) == 1 for k, t in groups.items()), 'missing iden')
        if case == 'graph':
            require({r[0] for r in refs} >= {b'thmb', b'dimg', b'cdsc'}, 'lost grid metadata')
        if case in ISO:
            tmap, = [k for k, v in types.items() if v == b'tmap']
            base, gain = groups[tmap]
            require(base == primary and gain != base, 'invalid tone map pair')
            if side:
                require(b'tmap' in top[b'ftyp'][8:] and entries[gain][3] & 1, 'gain visibility or brand')
                if codec == 'avif':
                    altr = dict(boxes(meta[b'grpl']))[b'altr']
                    require(altr[8:] == b''.join(i.to_bytes(4, 'big') for i in (2, tmap, base)), 'AVIF alternatives')
        left, right = [inspect(work, reader, path) for reader in libs]
        if case == 'nested' and not side:
            require(b'miaf' in top[b'ftyp'] and b'decode=2/0' in left[2] and b'error=2/0' in right[2],
                    f'unexpected MIAF nesting result {left[2]} {right[2]}')
        else:
            require(left == right, f'{path.name} different readers {left} {right}')
            require(b' main ' in left[2] and b'error=' not in left[2] and b'decode=' not in left[2],
                    f'{path.name} failed to decode {left[2]}')
            if case in ISO:
                expected = 142 if case == 'gain3' else 62
                require(re.search(rb' ISO=\d+/\d+/\d+ tmap=0/0/(\d+)/[a-f0-9]+ \d+x\d+/', left[2])
                        and f'tmap=0/0/{expected}/'.encode() in left[2], 'gain image was not decoded')
            if case == 'apple':
                require(b' Apple=2 32x32/' in left[2], 'missing Apple gain image')
        outputs.append((file, types, refs, media, meta.get(b'idat'), left))
        if side and case == 'steps':
            retry = folder / f'retry.{codec}'
            run(work / writer, lib, codec, 'reject', retry)
            require(retry.read_bytes() == file, 'failed incremental call changed the grid')
    (original, kinds, old, packets, desc, before), (rust, types, refs, media, descriptors, after) = outputs
    require(types == kinds and refs == old and packets == media and desc == descriptors, f'{case} changed graph or data')
    if case == 'nested':
        comparison = 'non-miaf'
    elif case in ISO:
        # The upstream generic item API leaves the gain visible. Compare the
        # base pixels, ISO payload and decoded gain independently of enumeration.
        require(before[2].split(b' main ')[1] == after[2].split(b' main ')[1], 'different renditions')
        comparison = 'iso-signaling'
    else:
        require(before == after, f'{case} different observations {before} {after}')
        comparison = 'identical' if original == rust else 'layout'
    size, pixels = re.search(rb' main (\d+x\d+)/([a-f0-9]+)', after[2]).groups()
    return dict(codec=codec, case=case, writer='cpp' if case.startswith('cpp-') else 'c',
                primary=primary, type=types[primary].decode(), size=size.decode(), items=len(types),
                grids=list(types.values()).count(b'grid'), overlays=list(types.values()).count(b'iovl'),
                identities=list(types.values()).count(b'iden'),
                tiles=sum(len(v) for k, v in groups.items() if types[k] == b'grid'),
                iso=3 if case == 'gain3' else int(case in ISO), decoded='exact' if case != 'nested' else 'rust-output',
                original_read='both-reject-miaf' if case == 'nested' else 'exact',
                rust_read='exact', comparison=comparison, original_bytes=len(original), rust_bytes=len(rust),
                rgb_fnv64=pixels.decode(), mdat_sha256=digest(media), original_sha256=digest(original),
                rust_sha256=digest(rust))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET/'c-api')
    parser.add_argument('--original', type=Path, default=LIB/'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(not args.original.samefile(args.rust), 'need separate libraries')
    libs = (args.original.absolute(), args.rust.absolute())
    os.environ['HEIF_RELATIONS_ALL_TILES'] = '1'
    with TemporaryDirectory(dir=args.work) as tmp:
        rows = [pair(args.work, libs, Path(tmp), codec, case)
                for codec in ('heic', 'avif') for case in CASES]
    path = args.work/'c-derived.csv'
    with path.open('w', newline='') as stream:
        table = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator='\n')
        table.writeheader()
        table.writerows(rows)
    if args.check:
        with (ROOT/'docs'/path.name).open() as stream:
            for old, row in zip(csv.DictReader(stream), rows, strict=True):
                for field in FIELDS:
                    require(old[field] == str(row[field]), f'changed {field} in {row}')
    print(len(rows), 'derived image pairs checked,', sum(r['decoded'] == 'exact' for r in rows),
          'both directions,', sum(r['comparison'] == 'identical' for r in rows), 'identical files')


if __name__ == '__main__':
    main()
