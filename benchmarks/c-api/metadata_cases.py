#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise item, property and metadata reads using local 1.23.7 test images."""

import argparse
import csv
import os
from pathlib import Path
from struct import pack, unpack_from
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, require

FULL = bytes(4)
CASES = {
    'linked': [
        (b'Exif', b'camera\0', b'\0\0\0\0II*\0\x08\0\0\0\0\0\0\0\0\0'),
        (b'mime', b'XMP\0application/rdf+xml\0\0', b'<x/>'),
        (b'uri ', b'identifier\0urn:example:caption\0', b'abc'),
        (b'mime', b'note\0text/plain\0identity\0', b'hello'),
        (b'iptc', b'orphan\0', b'unlinked'),
    ],
    'compressed': [
        # Fixed codings of b'hello' plus one unsupported content encoding.
        (b'mime', b'note\0text/plain\0deflate\0', bytes.fromhex('cb48cdc9c90700')),
        (b'mime', b'note\0text/plain\0compress_zlib\0', bytes.fromhex('789ccb48cdc9c90700062c0215')),
        (b'mime', b'note\0text/plain\0br\0', bytes.fromhex('0b028068656c6c6f03')),
        (b'mime', b'note\0text/plain\0x-sample\0', b'opaque'),
    ],
    'annotations': [],
}
ANNOTATIONS = [
    (b'udes', FULL + b'en\0name\0description\0one,two\0'),
    (b'udes', FULL + 'fr\0nom\0été\0\0'.encode()),
    (b'elng', FULL + b'fr-CA\0'),
    (b'taic', FULL + pack('>QIiB', 123456789012, 7000, -31, 2 << 6)),
    (b'itai', FULL + pack('>QB', 0x1122334455667788, 0xa0)),
    (b'xtst', b'\0opaque\0'),
    (b'uuid', bytes(range(16)) + b'raw'),
]


def box(kind, data):
    return pack('>I4s', 8 + len(data), kind) + data


def boxes(data):
    while data:
        n, kind = unpack_from('>I4s', data)
        require(8 <= n <= len(data), f'invalid fixture box {kind}')
        yield kind, data[8:n]
        data = data[n:]


def fixture(src, label):
    # Both upstream sources have one primary (ID 1), one mdat extent and
    # short property associations. Place mdat first so offsets stay absolute.
    top = dict(boxes(src.read_bytes()))
    meta = dict(boxes(top[b'meta'][4:]))
    require(meta[b'pitm'] == FULL + b'\0\1' and meta[b'iinf'][:6] == FULL + b'\0\1',
            'expected a single primary')
    ftyp = box(b'ftyp', top[b'ftyp'])
    media = top[b'mdat']
    entries = meta[b'iinf'][6:]
    offset = len(ftyp) + 8
    items = CASES[label]
    # The compressed cases use 32-bit IDs and split idat extents. The
    # ordinary cases use 16-bit IDs and a single mdat extent per item.
    wide = label == 'compressed'
    refs = pack('>I', int(wide) << 24)
    count = pack('>I' if wide else '>H', len(items) + 1)
    if wide:
        locations = b'\x02\0\0\0\x44\0' + count + pack('>IHHHII', 1, 0, 0, 1, offset, len(media))
        meta[b'idat'] = b''
    else:
        locations = FULL + b'\x44\0' + count + pack('>HHHII', 1, 0, 1, offset, len(media))
    linked = 0
    for ident, (kind, info, payload) in enumerate(items, 70000 if wide else 60000):
        if wide:
            entries += box(b'infe', pack('>IIH4s', 0x03000001, ident, 0, kind) + info)
            at = len(meta[b'idat'])
            locations += pack('>IHHHIIII', ident, 1, 0, 2, at, 2, at + 3, len(payload) - 2)
            meta[b'idat'] += payload[:2] + b'!' + payload[2:]
        else:
            entries += box(b'infe', pack('>IHH4s', 0x02000001, ident, 0, kind) + info)
            locations += pack('>HHHII', ident, 0, 1, offset + len(media), len(payload))
            media += payload
        if kind != b'iptc':
            refs += box(b'cdsc', pack('>IHI' if wide else '>HHH', ident, 1, 1))
            linked += 1
    meta[b'iinf'] = pack('>I', int(wide) << 24) + count + entries
    meta[b'iloc'] = locations
    if linked:
        meta[b'iref'] = refs

    props = dict(boxes(meta[b'iprp']))
    ipma = props[b'ipma']
    n = len(list(boxes(props[b'ipco'])))
    require(ipma[:11] == pack('>IIHB', 0, 1, 1, n), 'expected short associations')
    if label == 'annotations':
        props[b'ipco'] += b''.join(box(*entry) for entry in ANNOTATIONS)
        ids = bytes(range(n + 1, n + 1 + len(ANNOTATIONS)))
        n += len(ANNOTATIONS)
        props[b'ipma'] = ipma[:10] + bytes([n]) + ipma[11:] + ids
        meta[b'iprp'] = b''.join(box(*entry) for entry in props.items())
    data = ftyp + box(b'mdat', media) + box(b'meta', FULL + b''.join(box(*entry) for entry in meta.items()))
    return data, [1 + len(items), n, linked]


def inspect(client, provider, path):
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [str(provider.parent), env.get('LD_LIBRARY_PATH')]))
    lines = subprocess.check_output([client, provider, path], text=True, env=env, timeout=60)
    result = list(csv.reader(lines.splitlines()))
    require([row[0] for row in result] == ['items', 'properties', 'metadata'], lines)
    return [field for row in result for field in row[1:]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--prefix', type=Path, default=LIB / 'install')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    client = args.work / 'metadata'
    original = args.prefix / 'lib/libheif.so.1'
    require(not original.samefile(args.rust), 'expected two providers')
    samples = LIB / 'libheif-1.23.7/tests/data'
    rows = []
    with TemporaryDirectory(dir=args.work) as folder:
        for name in ('clap_cropped.heic', 'clap_cropped_irot_imir.avif'):
            for label in CASES:
                data, counts = fixture(samples / name, label)
                path = Path(folder) / f'{label}-{name}'
                path.write_bytes(data)
                ref = inspect(client, original, path)
                require(list(map(int, ref[::2])) == counts, f'{path.name}: {ref}, expected {counts}')
                rust = inspect(client, args.rust, path)
                require(ref == rust, f'{path.name}: {ref} vs {rust}')
                rows.append([name, label, *ref])
    out = args.work / 'c-metadata-cases.csv'
    with out.open('w', newline='') as f:
        writer = csv.writer(f, lineterminator='\n')
        writer.writerow('source fixture items item_fnv64 properties property_fnv64 metadata metadata_fnv64'.split())
        writer.writerows(rows)
    if args.check:
        require(out.read_bytes() == (ROOT / 'docs' / out.name).read_bytes(), 'metadata cases changed')
    print(f'{len(rows)} metadata controls matched')


if __name__ == '__main__':
    main()
