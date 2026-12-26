#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Write on each library, read each file with both libraries and three clients."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, require
from metadata_cases import boxes

C_CASES = ('auto portrait alpha assigned metadata uri compressed items properties '
           'aux depth group mixed errors').split()
CPP_CASES = ('cover', 'layered')
URI = b'urn:example:libheif:fixture'
FIELDS = 'codec writer case items properties metadata thumbnails auxiliary depth refs c_read cpp_read difference'.split()


def run(client, library, *args):
    env = dict(os.environ, LD_BIND_NOW='1')
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (str(library.parent), env.get('LD_LIBRARY_PATH'))))
    return subprocess.check_output([client, library, *args], env=env, timeout=90)


def inspect(work, library, path):
    return tuple(run(work/exe, library, path) for exe in ('metadata', 'relations', 'consumer'))


def records(file):
    root = dict(boxes(file))
    meta = dict(boxes(root[b'meta'][4:]))
    # The fixtures use short IDs, one extent per item and narrow associations.
    entries = dict((int.from_bytes(b[4:6], 'big'), b) for _, b in boxes(meta[b'iinf'][6:]))
    refs = [(kind, int.from_bytes(b[:2], 'big'), tuple(int.from_bytes(b[i:i+2], 'big')
             for i in range(4, len(b), 2))) for kind, b in boxes(meta.get(b'iref', b'')[4:])]
    iprp = dict(boxes(meta[b'iprp']))
    props = list(boxes(iprp[b'ipco']))
    associations = iprp[b'ipma']
    pos = 8
    for _ in range(int.from_bytes(associations[4:8], 'big')):
        count = associations[pos+2]
        group = associations[pos+3:pos+3+count]
        for code in group:
            require(1 <= code & 127 <= len(props), 'invalid property index')
            if props[(code & 127)-1][0] == b'auxC':
                require(code & 128, 'lost essential auxiliary type')
        pos += count+3
    require(pos == len(associations), 'incomplete property list')
    return entries, refs, root[b'mdat']


def compare(work, libraries, codec, case, folder):
    writer = 'cpp' if case in CPP_CASES else 'c'
    client = work/('author-cpp' if writer == 'cpp' else 'author')
    results = []
    for name, library in libraries.items():
        file = folder/f'{name}-{case}.{codec}'
        control = run(client, library, codec, case, file)
        a, b = [inspect(work, reader, file) for reader in libraries.values()]
        require(a == b, f'{file.name}: different readers {a} {b}')
        results.append((file.read_bytes(), control, a))
        if name == 'rust' and case == 'errors':
            after = folder/f'rollback.{codec}'
            run(client, library, codec, 'rollback', after)
            require(after.read_bytes() == file.read_bytes(), 'a failed edit changed subsequent output')
    (original, first, views), (rust, second, other) = results
    require(first == second, f'{case}: writer IDs or error codes differ: {first} vs {second}')
    entries, refs, media = records(original)
    new, links, payload = records(rust)
    require(media == payload and media, f'{case}: changed media or metadata payload')
    require(refs == links, f'{case}: reference order or direction changed')
    difference = 'none'
    if case == 'uri':
        # libheif 1.23.7 drops item_uri_type only on the generic metadata path.
        # Keep the requested field. The low-level add_uri_item round-trips on both.
        require(entries[2][12:] == b'\0\0' and new[2][12:] == b'\0'+URI+b'\0', 'URI field changed')
        require(views[1:] == other[1:], 'unexpected URI image or C++ difference')
        difference = 'uri-preserved'
    else:
        require(views == other, f'{case}: changed decoded content or metadata')
        require(original == rust, f'{case}: changed serialization')
    values = [r.split(',') for r in views[0].decode().splitlines()]
    items, properties, metadata = [int(v[1]) for v in values]
    require(items == len(entries) and items > 0 and properties > 0, 'file could not be reopened')
    if case == 'group':
        require((b'cdsc', 4, (2, 1)) in refs, 'lost ordered group')
    if case == 'mixed':
        require((b'thmb', 7, (1,)) in refs and (b'auxl', 15, (14,)) in refs, 'wrong image slots')
    if case == 'errors':
        require(len(first.split()) == 11, 'missing error checks')
    if case in ('metadata', 'cover', 'mixed'):
        require(b'\0\0\0\x06Exif\0\0II*\0' in media, 'TIFF header offset')
    counts = [int(line.split(',')[1].split()[0]) for line in views[1].decode().splitlines()[:3]]
    require(len(counts) == 3, 'missing relation records')
    if case == 'compressed':
        require(b'error=4/3005' in views[2] and b'\x4b\x4c\x4a\x06\x00' in media, 'raw deflate')
    else:
        require(b' main ' in views[2] and b'error=' not in views[2], 'C++ pixel read failed')
    return dict(codec=codec, writer=writer, case=case, items=items, properties=properties, metadata=metadata,
                thumbnails=counts[0], auxiliary=counts[1], depth=counts[2], refs=len(refs),
                c_read='exact', cpp_read='4/3005' if case == 'compressed' else 'exact', difference=difference,
                original_bytes=len(original), rust_bytes=len(rust),
                mdat_sha256=sha256(media).hexdigest(), original_sha256=sha256(original).hexdigest(),
                rust_sha256=sha256(rust).hexdigest(), original_view=sha256(b''.join(views)).hexdigest(),
                rust_view=sha256(b''.join(other)).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET/'c-api')
    parser.add_argument('--original', type=Path, default=LIB/'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(not args.original.samefile(args.rust), 'expected two libraries')
    libraries = {'original': args.original.absolute(), 'rust': args.rust.absolute()}
    with TemporaryDirectory(dir=args.work) as tmp:
        rows = [compare(args.work, libraries, codec, case, Path(tmp)) for codec in ('heic', 'avif')
                for case in (*C_CASES, *CPP_CASES)]
    path = args.work/'c-author.csv'
    with path.open('w', newline='') as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)
    if args.check:
        # Native codec versions may change absolute packet sizes and hashes.
        with (ROOT/'docs'/path.name).open() as stream:
            for old, row in zip(csv.DictReader(stream), rows, strict=True):
                for field in FIELDS:
                    require(old[field] == str(row[field]), f'changed {field} in {row}')
    print(len(rows), 'authoring pairs checked with C and C++ readers,',
          sum(r['difference'] == 'none' for r in rows), 'identical files')


if __name__ == '__main__':
    main()
