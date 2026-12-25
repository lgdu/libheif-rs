#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Repack local public movies in a temporary directory. Keep the originals intact."""

import argparse
import csv
import io
from pathlib import Path
from tempfile import TemporaryDirectory

from annotations import boxes
from interop import ROOT, require, run


def track_items(data):
    # Check the public Exif/XMP fixtures independently. They have 16-bit
    # IDs, exactly one extent per item and either file or idat offsets.
    moov = next(boxes(data, b'moov'))
    items = {}
    for i, track in enumerate(boxes(moov, b'trak')):
        for meta in boxes(track, b'meta'):
            body = meta[4:]
            loc = next(boxes(body, b'iloc'))
            inline = next(boxes(body, b'idat'), b'')
            pos = 4

            def field(width):
                nonlocal pos
                end = pos + width
                require(end <= len(loc), 'truncated location')
                pos = end
                return int.from_bytes(loc[end - width : end], 'big')

            flags = field(2)
            for _ in range(field(2)):
                key = field(2)
                method = field(2) if loc[0] == 1 else 0
                require(method in (0, 1) and field(2) == 0, 'external extent')
                base = field((flags >> 4) & 15)
                require(field(2) == 1, 'extent count')
                offset = base + field(flags >> 12)
                size = field((flags >> 8) & 15)
                buf = inline if method else data
                require(offset + size <= len(buf), 'extent bounds')
                items[i, key] = buf[offset : offset + size]
            require(pos == len(loc), 'location tail')
    return items


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--avif-data', type=Path, default=ROOT / 'target/avif-iso/official')
    ap.add_argument('--heic-data', type=Path, default=ROOT / 'target/heic-public/data')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    work = args.work
    report = io.StringIO()
    table = csv.writer(report, lineterminator='\n')
    table.writerow('repository path tracks samples shared_first track_items packets libheif_gimi'.split())
    with (ROOT / 'docs/avif-sequence.csv').open() as f:
        sources = dict.fromkeys((r['repository'], r['path']) for r in csv.DictReader(f))
    sources['heic.fyi', 'image-sequence.heics'] = None
    with TemporaryDirectory(dir=work) as folder:
        for repo, name in sources:
            heic = repo == 'heic.fyi'
            codec = 'heic' if heic else 'avif'
            src = (args.heic_data if heic else args.avif_data) / repo / name
            dest = Path(folder) / src.name
            tracks, count, shared, primary = map(
                int, run(work / 'rust', 'update-public', codec, src, dest).stdout.split()
            )
            # All repeating tracks here have one physical sample per frame
            # and the same length. Audio is not exposed by libheif 1.23.7.
            limit = count // tracks if count % tracks == 0 else 0
            results = []
            for path in (src, dest):
                try:
                    results.append(
                        run(work / 'reference', 'update-packets', codec, path, 8, limit, 'public').stdout
                    )
                except ValueError as exc:
                    if "No 'pitm' box" not in str(exc) or repo != 'libavif' or 'Chimera' not in name:
                        raise
                    results.append(None)
            require(results[0] == results[1], 'libheif packets and timestamps')
            status = 'no-pitm' if results[0] is None else 'exact'
            if results[0] is not None:
                tags = run(work / 'reference', 'update-read', codec, dest, 8, 0, 'public').stdout
                require(tags == f'{primary} updated first'.encode(), f'{name}: {tags!r}')
            old = track_items(src.read_bytes())
            new = track_items(dest.read_bytes())
            require(all(new.get(k) == v for k, v in old.items()), 'track Exif/XMP changed')
            table.writerow([repo, name, tracks, count, shared, len(old), 'exact', status])
            print(repo, name, count, flush=True)
    path = work / 'annotation-public.csv'
    path.write_bytes(report.getvalue().encode())
    if args.check:
        require(
            path.read_bytes() == (ROOT / 'docs' / path.name).read_bytes(), 'public annotation regression'
        )


if __name__ == '__main__':
    main()
