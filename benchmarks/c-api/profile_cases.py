#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare source and decoded profiles on fixed libheif streams with controlled properties."""

import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
from struct import pack, pack_into, unpack_from
import subprocess
from tempfile import TemporaryDirectory

from compare import LIB, ROOT, TARGET, require

GOLDEN = ROOT / 'docs/c-profile-cases.csv'
DATA = LIB / 'libheif-1.23.7/tests/data'
DIGESTS = {
    'clap_cropped.heic': '54c62d0cb9e3ee09537788f9af59fff245791a681a80a16b27da1c23488a8e29',
    'clap_cropped_irot_imir.avif': '15d854779bb939ee34e887ad69ab57c8837b74ffe2e394e4f40453dc04bbbf9d',
    'with-alpha-512x512.heic': 'dac399d3bf1019baaf5f88eef8b277087d0643e735db947c42355237bb9d0221',
}
GROUPS = ['read', 'handle-profile', 'handle-hdr', 'image-profile', 'image-hdr']
MODES = ('native', 'passthrough', 'explicit', 'rgb')


def source(name):
    data = (DATA / name).read_bytes()
    require(sha256(data).hexdigest() == DIGESTS[name], f'changed fixture {name}')
    return data


def variant(data, cicp, properties):
    """These two pinned files have one ipma entry and one absolute iloc base offset."""
    data = bytearray(data)
    pos = {kind: data.index(kind.encode()) - 4
           for kind in ('meta', 'iprp', 'ipco', 'ipma', 'iloc', 'colr', 'mdat')}
    ipma, mdat, colr = pos['ipma'], pos['mdat'], pos['colr']
    count = data[ipma + 18]
    require(data[colr + 8:colr + 19] == b'nclx' + pack('>HHHB', 1, 13, 6, 128), 'colr layout')
    require(ipma + 19 + count == mdat and
            unpack_from('>I', data, pos['iloc'] + 20)[0] == mdat + 8, 'offset layout')
    data[colr + 12:colr + 19] = pack('>HHHB', *cicp)
    extra = b''.join(pack('>I4s', 8 + len(b), kind) + b for kind, b in properties)
    n = len(properties)
    for off, delta in ((pos['meta'], len(extra) + n), (pos['iprp'], len(extra) + n),
                       (pos['ipco'], len(extra)), (ipma, n), (pos['iloc'] + 20, len(extra) + n)):
        pack_into('>I', data, off, unpack_from('>I', data, off)[0] + delta)
    data[ipma + 18] += n
    data[mdat:mdat] = bytes(range(count + 1, count + 1 + n))
    data[ipma:ipma] = extra
    return data


def cases():
    raw = source('with-alpha-512x512.heic')
    start = raw.index(b'colrprof') + 8
    icc = raw[start:start + 672]
    require(unpack_from('>I', icc)[0] == len(icc), 'ICC layout')
    display = [(b'pasp', pack('>II', 4, 3)),
               (b'clli', pack('>HH', 1000, 400)),
               (b'mdcv', pack('>8HII', 34000, 16000, 13250, 34500, 7500, 3000, 15635, 16450, 10000000, 5)),
               (b'amve', pack('>IHH', 100000, 15635, 16450)),
               (b'ndwt', pack('>II', 0, 2030000))]
    bounds = [(b'clli', bytes(4)), (b'ndwt', bytes(8)),
              (b'mdcv', pack('>8HII', 4, 4, 5, 5, 37000, 42000, 37001, 42001, 100000001, 50000))]
    for name in ('clap_cropped.heic', 'clap_cropped_irot_imir.avif'):
        data = source(name)
        suffix = Path(name).suffix[1:]
        for primaries in (1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 22):
            b = variant(data, (primaries, 13, 6, 128), [])
            yield suffix, f'primaries-{primaries}', b, ('passthrough',)
        for kind in (b'prof', b'rICC'):
            b = variant(data, (9, 16, 9, 0), [(b'colr', kind + icc), *display])
            yield suffix, kind.decode(), b, MODES
        yield suffix, 'hlg', variant(data, (1, 18, 6, 128), []), MODES
        for case, signals in [('primaries', (3, 13, 6, 128)), ('transfer', (1, 19, 6, 128)),
                              ('matrix', (1, 13, 3, 128))]:
            yield suffix, f'reserved-{case}', variant(data, signals, []), ('passthrough',)
        # An explicit BT.2020 target inherits transfer; if no conversion
        # is needed even an unspecified value survives unmodified.
        yield suffix, 'direct-transfer', variant(data, (9, 2, 9, 0), []), MODES
        yield suffix, 'converted-transfer', variant(data, (9, 2, 1, 0), []), MODES
        yield suffix, 'limited', variant(data, (2, 2, 2, 0), []), MODES
        yield suffix, 'bounds', variant(data, (1, 13, 6, 128), bounds), MODES
        yield suffix, 'unspecified', variant(data, (2, 2, 2, 128), []), MODES


def read(client, provider, path, mode):
    paths = os.pathsep.join(filter(None, (str(provider.parent), os.getenv('LD_LIBRARY_PATH'))))
    env = dict(os.environ, LD_LIBRARY_PATH=paths, LD_BIND_NOW='1', HEIF_PROFILE_MODE=mode)
    output = subprocess.run([client, provider, path], env=env, text=True,
                            capture_output=True, timeout=30, check=True)
    result = dict(line.split(',', 1) for line in output.stdout.splitlines())
    require(list(result) == GROUPS and result['read'] == '0/0' and result['image-hdr'] != 'skipped',
            f'{provider} {path} {mode}: {output.stdout}')
    return result, sha256(output.stdout.encode()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=TARGET / 'c-api')
    parser.add_argument('--original', type=Path, default=LIB / 'install/lib/libheif.so.1')
    parser.add_argument('--rust', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = []
    with TemporaryDirectory(dir=args.work) as tmp:
        for suffix, case, data, modes in cases():
            path = Path(tmp) / f'{case}.{suffix}'
            path.write_bytes(data)
            for mode in modes:
                (a, ah), (b, bh) = [read(args.work / 'profiles', lib.absolute(), path, mode)
                                    for lib in (args.original, args.rust)]
                diff = [key for key in GROUPS if a[key] != b[key]]
                rows.append([suffix, case, mode, a['handle-profile'], a['image-profile'],
                             a['handle-hdr'], a['image-hdr'], ah, bh, ' '.join(diff)])
                for key in diff:
                    print(suffix, case, mode, key, a[key], b[key])
    require(len(rows) == 94, 'incomplete profile matrix')
    out = args.work / GOLDEN.name
    with out.open('w', newline='') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(['format', 'case', 'mode', 'handle-profile', 'image-profile',
                         'handle-hdr', 'image-hdr', 'original_sha256', 'rust_sha256', 'differences'])
        writer.writerows(rows)
    require(all(not row[-1] for row in rows), 'profile mismatch')
    if args.check:
        require(out.read_bytes() == GOLDEN.read_bytes(), 'profile snapshot changed')
    print(f'profile cases: {len(rows)}/{len(rows)} exact')


if __name__ == '__main__':
    main()
