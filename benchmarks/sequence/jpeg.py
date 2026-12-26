#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read JPEG HEIF images and Motion JPEG streams with pinned libheif."""

import argparse
from hashlib import sha256
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from interop import ROOT, require
from profiles import save

MIXED = ('movie-switch', 'movie-reorder')
FORMATS = ('gray', '420', '422', '444')
QUALITIES = (0, 50, 90, 100)


def validate_suite(work, suite, count):
    report = ElementTree.parse(work / (suite + '.xml'))
    results = report.find('testsuite')
    require(results is not None and results.get('name') == suite, suite)
    for key in ('failures', 'errors', 'skipped'):
        require(results.get(key) == '0', f'{suite} {key}')
    cases = results.findall('testcase')
    require(len(cases) == count and all(c.get('status') == 'run' for c in cases), suite)


def local_mock(path):
    """Fill in the omitted movie headers on the two upstream test fixtures only.

    The upstream generator uses zero matrices and a zero tkhd with no dinf.
    Preserve the sample table mapping, timestamps and all packet bytes.
    """
    src = path.read_bytes()
    data = bytearray(src)
    for box, offset in [(b'mvhd', 52), (b'tkhd', 56)]:
        i = data.index(box) + offset
        require(data[i : i + 36] == bytes(36), str(box))
        struct.pack_into('>9I', data, i, 65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30)
    i = data.index(b'tkhd')
    struct.pack_into('>Q', data, i + 32, 2**64 - 1)
    struct.pack_into('>II', data, i + 92, 4 << 16, 4 << 16)
    # dinf/dref with a single self-contained url entry.
    dinf = bytes.fromhex('0000002464696e660000001c6472656600000000000000010000000c75726c2000000001')

    def shift(pos):
        (val,) = struct.unpack_from('>I', data, pos)
        struct.pack_into('>I', data, pos, val + len(dinf))

    for key in (b'moov', b'trak', b'mdia', b'minf'):
        shift(data.index(key) - 4)
    i = data.index(b'stco') + 8
    (chunks,) = struct.unpack_from('>I', data, i)
    for j in range(chunks):
        shift(i + 4 * (j + 1))
    i = data.index(b'stbl') - 4
    data[i:i] = dinf
    require(data[data.index(b'mdat') :] == src[src.index(b'mdat') :], 'mock media changed')
    dest = path.with_name('local-' + path.name)
    dest.write_bytes(data)
    return dest.name


def budget(directory, run):
    for name, before in [('mock-jpeg', 0), ('mock-switch', 10)]:
        fixture = local_mock(directory / name)
        (directory / 'request').write_text(fixture)
        run('reference', 'budget jpeg*')
        ref = int((directory / 'pushes').read_text())
        hevc, jpeg = map(int, run('worker', 'mock', fixture).split())
        require((hevc, jpeg, ref) == (before, 1, before + 1), name)
        yield name, hevc, jpeg, hevc + jpeg, ref, 'limit'


def encoding(directory, run):
    pairs = [(f'still-rust-{q}', f'still-ref-{q}', q) for q in QUALITIES]
    for rust, ref, quality in [*pairs, ('movie-420', 'movie-ref', 90)]:
        if rust.startswith('movie'):
            for name in (ref, rust):
                require(
                    bytes.fromhex('00000010636373740000000080000000') in (directory / name).read_bytes(),
                    name + ' coding constraints',
                )
        data = run('worker', 'packets', rust)
        require(data and data == run('worker', 'packets', ref), f'compressed packets differ for {rust}')
        samples = 3 if rust.startswith('movie') else 1
        yield (
            rust,
            quality,
            samples,
            len(data) - (12 if samples == 3 else 0),
            (directory / rust).stat().st_size,
            (directory / ref).stat().st_size,
            sha256(data).hexdigest(),
            'same',
        )


def expected(file, plugin):
    if file in MIXED:
        return [(64, 64, 1, dt) for dt in ([40] * 10 + [27, 53] + [40] * 10) * 2]
    suffix = file.split('-')[-1]
    fmt = FORMATS.index(suffix) if suffix in FORMATS else 1
    if plugin == 'jpeg' and fmt:
        fmt = 1
    if file.startswith('still'):
        return [(65, 47, fmt, 0)]
    widths = [64, 96, 64] if file in ('movie-resize', 'movie-video') else [64] * 3
    return [(w, 64, fmt, dt) for w, dt in zip(widths, (100, 250, 400))] * 2


def verify(records, data, label):
    offset = 0
    for i, record in enumerate(records):
        require(struct.unpack_from('<IIII', data, offset) == record, f'{label} unexpected frame {i}')
        w, h, fmt, _ = record
        offset += 16 + w * h
        if fmt:
            cw = w if fmt == 3 else (w + 1) // 2
            ch = h if fmt != 1 else (h + 1) // 2
            offset += 2 * cw * ch
    require(offset == len(data), f'{label} truncated or extra frame')


def interop(directory, run):
    files = [f'still-{who}-{q}' for who in ('rust', 'ref') for q in QUALITIES]
    files += [f'still-{mode}-{fmt}' for mode in ('full', 'split') for fmt in FORMATS]
    files += ['movie-ref', *['movie-' + fmt for fmt in FORMATS], 'movie-resize', 'movie-video', *MIXED]
    for file in files:
        movie = file.startswith('movie')
        for plugin in ('auto', 'ffmpeg') if file in MIXED else ('jpeg', 'ffmpeg'):
            records = expected(file, plugin)
            for threads in (1, 4) if movie else (1,):
                label = f'{file} {plugin} {threads}'
                (directory / 'request').write_text(label + ' 0')
                run('reference', 'read jpeg*')
                ref = (directory / 'decoded').read_bytes()
                data = run('worker', 'read', file, plugin, threads)
                verify(records, data, label)
                require(data == ref, f'{label} frame header or visible pixels differ')
                yield (
                    file,
                    'libheif' if '-ref' in file else 'rust',
                    plugin,
                    threads,
                    len(records),
                    sum(r[3] for r in records),
                    2 * len(records) if movie else 0,
                    sha256(data).hexdigest(),
                    'same',
                )


def hidden(directory, run, rows):
    """Compare display and physical output separately for HEVC-only INT_MIN slots."""
    movie = (directory / 'movie-hidden').read_bytes()
    offsets = (1 << 24, 5, 4, 0, 1, -(1 << 31), 11, -40, 1, -(1 << 31), 5, -80)
    require(b'ctts' + struct.pack('>12i', *offsets) in movie, 'non-output composition offsets')
    length = 16 + 64 * 64 * 3 // 2
    for row in rows:
        if row[0] != 'movie-switch':
            continue
        plugin, threads = row[2:4]
        label = f'movie-hidden {plugin} {threads}'
        (directory / 'request').write_text(label + ' 0')
        run('reference', 'read jpeg*')
        ref = (directory / 'decoded').read_bytes()
        data = run('worker', 'read', 'movie-hidden', plugin, threads)
        physical = expected('movie-switch', plugin)
        verify(physical, ref, label)
        require(sha256(ref).hexdigest() == row[7], 'libheif physical output changed')
        keep = [i for i in range(len(physical)) if i % 22 not in (4, 16)]
        visible = [physical[i] for i in keep]
        verify(visible, data, label)
        require(
            data == b''.join(ref[i * length : (i + 1) * length] for i in keep),
            'visible pixels or durations',
        )
        yield (
            plugin,
            threads,
            len(physical),
            len(visible),
            sum(f[3] for f in physical),
            sum(f[3] for f in visible),
            len(visible) * 2,
            sha256(ref).hexdigest(),
            sha256(data).hexdigest(),
            'libheif-displays-hidden',
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/jpeg-interop')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    validate_suite(work, 'sequence_no_decoder_output', 8)
    validate_suite(work, 'jpeg_coded_size', 2)
    with TemporaryDirectory(dir=work) as tmp:
        directory = Path(tmp)

        def run(tool, *argv):
            cmd = [work / ('jpeg-' + tool), *map(str, argv)]
            process = subprocess.run(cmd, cwd=directory, capture_output=True, timeout=60)
            if process.returncode:
                raise RuntimeError(f'{cmd} failed {process.stdout[-1024:]!r} {process.stderr[-1024:]!r}')
            return process.stdout

        run('reference', 'make jpeg*')
        run('worker', 'generate')
        save(
            work,
            'jpeg-budget',
            'fixture hevc jpeg rust_pushes libheif_pushes stop',
            budget(directory, run),
            args.check,
        )
        save(
            work,
            'jpeg-encoding',
            'input quality samples coded_bytes rust_bytes libheif_bytes packets_sha256 result',
            encoding(directory, run),
            args.check,
        )
        rows = list(interop(directory, run))
        save(
            work,
            'jpeg-interop',
            'input writer decoder requested_threads pictures ticks rust_seeks frames_sha256 result',
            rows,
            args.check,
        )
        save(
            work,
            'jpeg-hidden',
            'decoder requested_threads libheif_frames rust_frames libheif_ticks rust_ticks rust_seeks libheif_sha256 rust_sha256 result',
            hidden(directory, run, rows),
            args.check,
        )
        print(
            len(rows),
            'comparisons,',
            sum(r[4] for r in rows),
            'pictures,',
            sum(r[6] for r in rows),
            'seeks',
        )


if __name__ == '__main__':
    main()
