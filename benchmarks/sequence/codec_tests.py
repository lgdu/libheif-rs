#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit upstream codec test executions and cross-read 12 independently encoded pairs."""
import argparse
from hashlib import sha256
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from interop import ROOT, require
from profiles import save

# Source TEST_CASE declarations, sections/generators, captured in-memory reads.
SUITES = {
    'avc_box': (5, 5, 0),
    'encode_htj2k': (2, 0, 0),
    'encode_jpeg2000': (2, 0, 0),
    'ffmpeg_decode_bitdepth': (2, 2, 0),
    'inband_coded_size_limit': (5, 0, 5),
    'jpeg2000': (40, 4, 0),
    'jpeg2000_openjpeg_grid_limit': (3, 4, 7),
    'jpeg2000_signed_components': (1, 2, 2),
}


def audit(work):
    for name, (roots, details, calls) in SUITES.items():
        suite = ElementTree.parse(work / 'results' / (name + '.xml')).find('testsuite')
        require(suite is not None and suite.get('name') == name, name)
        for field in ('errors', 'failures', 'skipped'):
            require(suite.get(field) == '0', f'{name} {field}')
        tests = suite.findall('testcase')
        require(tests and all(t.get('status') == 'run' for t in tests), name)
        files = sorted((work / 'fixtures' / name).glob('*.heif'))
        require([f.name for f in files] == [f'{i:03}.heif' for i in range(calls)], name)
        digests = [sha256(f.read_bytes()).digest() for f in files]
        yield (
            name, roots, details, len(tests), int(suite.get('tests')), 'passed', calls,
            sha256(b''.join(digests)).hexdigest() if digests else '',
        )


def payload(data):
    # These single-item test encoders each write exactly one ordinary mdat.
    # Reject other layouts rather than searching inside the codestream.
    found = None
    while data:
        n, tag = struct.unpack_from('>I4s', data)
        require(8 <= n <= len(data), 'invalid top-level box')
        if tag == b'mdat':
            require(found is None, 'multiple mdat boxes')
            found = data[8:n]
        data = data[n:]
    require(found and found.startswith(b'\xff\x4f'), 'missing JPEG 2000 payload')
    return found


def cases():
    for depth in (8, 10, 12, 16):
        for prefix, chroma in (('mono', 0), ('yuv444_', 3)):
            yield f'ffmpeg_j2k_{prefix}{depth}.heif', 'ffmpeg', (64, 48, chroma, depth)
    for codec in ('j2k', 'htj2k'):
        for mode in ('lossy', 'lossless'):
            yield f'encode_{codec}_rgb_{mode}.heif', 'openjpeg', (1024, 768, 3, 8)


def cross_read(work, reference, tmp):
    for name, backend, shape in cases():
        sources = [('upstream', work / 'fixtures' / name), ('rust', work / 'rust-j2k' / name)]
        width, height, chroma, depth = shape
        packet, pixels = None, None
        for origin, path in sources:
            data = payload(path.read_bytes())
            require(packet is None or packet == data, f'{name} codestream changed')
            packet = data
            out = tmp / (origin + '.raw')
            subprocess.run([reference, 'decode', 'still', backend, path, out], check=True, timeout=60)
            raw = out.read_bytes()
            require(struct.unpack_from('<5I', raw) == (*shape, 0), f'{name} geometry or depth')
            native = raw[20:]
            require(len(native) == width * height * (3 if chroma else 1) * (1 if depth == 8 else 2), name)
            actual = (work / 'rust-j2k' / f'{name}.{origin}.raw').read_bytes()
            require(native == actual, f'{name} decoding differs for {origin} output')
            require(pixels is None or pixels == native, f'{name} reconstruction differs')
            pixels = native
        yield (
            name, backend, width, height, '444' if chroma else 'mono', depth,
            *(f.stat().st_size for _, f in sources), len(packet), sha256(packet).hexdigest(),
            len(pixels), sha256(pixels).hexdigest(), 'exact', 'exact', 'exact',
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/codec-tests')
    parser.add_argument('--reference', type=Path, default=ROOT / 'target/j2k/j2k-reference')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    suites = list(audit(work))
    save(work, 'codec-upstream', 'suite roots details executions assertions libheif_1_23_7 reader_calls inputs_sha256',
         suites, args.check)
    with TemporaryDirectory(dir=work) as tmp:
        rows = list(cross_read(work, args.reference.resolve(), Path(tmp)))
    save(work, 'codec-cross-read',
         'file decoder width height chroma depth libheif_bytes rust_bytes packet_bytes packet_sha256 '
         'plane_bytes planes_sha256 codestream libheif_reads_rust rust_reads_libheif', rows, args.check)
    print(f'{len(suites)} suites, {sum(r[3] for r in suites)} executions, {sum(r[4] for r in suites)} assertions')
    print(f'{len(rows)} pairs, {sum(r[8] for r in rows)} packet bytes, {sum(r[10] for r in rows)} plane bytes exact')


if __name__ == '__main__':
    main()
