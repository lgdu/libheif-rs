#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read deterministic JPEG 2000 and HTJ2K files without storing media."""

import argparse
from array import array
from concurrent.futures import ThreadPoolExecutor
from itertools import product
import math
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree
from interop import ROOT, require
from profiles import save

DURATIONS = (100, 250, 400)
READERS = ('openjpeg', 'ffmpeg')
TOOLS = ('rust', 'libheif')


def invoke(tmp, tool, *args, timeout=30):
    p = subprocess.run(
        [tool, *map(str, args)], cwd=tmp, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout
    )
    if p.returncode:
        raise RuntimeError(f'{tool.name} {args} returned {p.returncode} {p.stderr.decode()[-480:]}')
    return p.stdout.decode()


def source(w, h, c, b, frame):
    result = array('B' if b == 8 else 'H')
    for plane in range(3 if c else 1):
        width = (w + 1) // 2 if plane and c != 3 else w
        height = (h + 1) // 2 if plane and c == 1 else h
        result.extend(
            (x * 17 + y * 11 + plane * 191 + frame * 73 + (x * y % 29) * 3) % (1 << b)
            for y in range(height)
            for x in range(width)
        )
    return result.tobytes()


def unpack(data, size, w, h, c, b, kind):
    times = {'movie': DURATIONS * 2, 'single': (100,), 'still': (0,)}[kind]
    pixels = []
    for dt in times:
        header = struct.unpack_from('<5I', data)
        require(header == (w, h, c, b, dt), f'got {header} expected {(w, h, c, b, dt)}')
        pixels.append(data[20 : size + 20])
        data = data[size + 20 :]
    require(not data and len(pixels[-1]) == size, 'frame count or size')
    if kind == 'movie':
        require(pixels[:3] == pixels[3:], 'loop changed')
    return b''.join(pixels[:3])


def values(buf, b):
    return memoryview(buf).cast('B' if b == 8 else 'H')


def metrics(a, b, depth):
    require(len(a) == len(b), 'different plane lengths')
    if a == b:
        return 0, 'inf'
    errors = [abs(x - y) for x, y in zip(values(a, depth), values(b, depth))]
    mse = sum(x * x for x in errors) / len(errors)
    return max(errors), f'{10 * math.log10(((1 << depth) - 1) ** 2 / mse):.4f}'


def case(tmp, tools, codec, kind, w, h, c, b, mode):
    movie = kind == 'movie'
    raw = b''.join(source(w, h, c, b, i) for i in range(3 if movie else 1))
    (tmp / 'raw').write_bytes(raw)
    # libheif 1.23.7 reuses one OpenJPH codestream object and fails
    # on the second write_headers. Compare real one-sample tracks both ways
    # and keep Rust multi-frame playback separate.
    multi_ht = codec == 'ht' and movie
    writers = ('rust',) if multi_ht else TOOLS
    rows = []
    for writer in writers:
        invoke(tmp, tools[writer], 'encode', kind, codec, w, h, c, b, mode, writer)
        if (kind, w, h, c, b, mode) == ('still', 96, 64, 1, 8, 'lossless' if codec == 'j2k' else 'lossy'):
            invoke(tmp, tools[writer], 'encode', kind, codec, w, h, c, b, 'default', 'default')
            require(
                (tmp / 'default').read_bytes() == (tmp / writer).read_bytes(), 'unexpected encoder defaults'
            )
        for plugin in READERS:

            def read(reader):
                invoke(tmp, tools[reader], 'decode', kind, plugin, writer, 'decoded')
                return unpack(
                    (tmp / 'decoded').read_bytes(), len(raw) // (3 if movie else 1), w, h, c, b, kind
                )

            actual = None
            try:
                actual = read('rust')
            except RuntimeError as err:
                if not (
                    codec == 'ht'
                    and plugin == 'ffmpeg'
                    and mode == 'lossless'
                    and 'unverified FFmpeg HTJ2K reconstruction' in str(err)
                ):
                    raise
            if plugin == 'openjpeg':
                primary = actual
            ref_mode = 'direct'
            try:
                ref = read('libheif')
            except RuntimeError as err:
                if not (multi_ht and plugin == 'ffmpeg' and 'Error in avcodec_send_packet' in str(err)):
                    raise
                # For an upstream playback error, compare identical sample
                # bytes in a fresh reference context per frame.
                ref_mode = 'separate-frames'
                invoke(tmp, tools['rust'], 'split', writer)
                parts = []
                for index in range(3):
                    invoke(tmp, tools['libheif'], 'decode', 'still', plugin, f'frame-{index}', 'decoded')
                    parts.append(unpack((tmp / 'decoded').read_bytes(), len(raw) // 3, w, h, c, b, 'still'))
                ref = b''.join(parts)
            ref_source = metrics(ref, raw, b)
            if actual is None:
                require(
                    primary == raw and ref != raw, 'rejection without demonstrated divergent reconstruction'
                )
                diff = src = cross = ('', '')
                frames = seeks = 0
            else:
                require(actual == ref, 'same codec differs from reference')
                require(mode != 'lossless' or actual == raw, 'incorrect reversible output')
                diff = metrics(actual, ref, b)
                src = metrics(actual, raw, b)
                cross = metrics(actual, primary, b)
                require(cross[0] <= 1, 'unexpected cross-decoder error')
                frames = 6 if movie else 1
                seeks = 12 if movie else 2 if kind == 'single' else 0
            rows.append(
                [
                    codec,
                    kind,
                    w,
                    h,
                    [400, 420, 422, 444][c],
                    b,
                    mode,
                    writer,
                    plugin,
                    frames,
                    seeks,
                    'ok' if actual is not None else 'rejected-divergent',
                    ref_mode,
                    *diff,
                    *src,
                    *cross,
                    *ref_source,
                ]
            )
    if multi_ht:
        return rows, None
    packets = [(tmp / (name + '.packet')).read_bytes() for name in TOOLS]
    require(packets[0] == packets[1], 'encoder payload differs')
    sizes = [(tmp / name).stat().st_size for name in TOOLS]
    return rows, [
        codec,
        kind,
        w,
        h,
        [400, 420, 422, 444][c],
        b,
        mode,
        *sizes,
        *map(len, packets),
        int(packets[0] == packets[1]),
    ]


def sweep(work, tools, check):
    """Vary OpenJPH decompositions, checking the unmodified upstream output first."""

    def compare(scenario):
        (w, h), c, b, levels = scenario
        with TemporaryDirectory(dir=work) as d:
            tmp = Path(d)
            raw = source(w, h, c, b, 0)
            (tmp / 'raw').write_bytes(raw)
            args = ('encode', 'still', f'ht-{levels}', w, h, c, b, 'lossless')
            invoke(tmp, tools['libheif'], *args, 'image')

            def pixels(reader, plugin, name='image'):
                invoke(tmp, tools[reader], 'decode', 'still', plugin, name, 'decoded')
                return unpack((tmp / 'decoded').read_bytes(), len(raw), w, h, c, b, 'still')

            opj = pixels('libheif', 'openjpeg')
            ref = pixels('libheif', 'ffmpeg')
            try:
                invoke(tmp, tools['rust'], *args, 'rust')
                encoder = 'ok'
            except RuntimeError as err:
                if levels or 'zero-level reversible HTJ2K' not in str(err):
                    raise
                encoder = 'rejected-zero'
            if levels:
                require(
                    pixels('rust', 'openjpeg', 'rust') == opj == raw, 'OpenJPEG reversible reconstruction'
                )
                require(pixels('rust', 'openjpeg') == raw, 'reference reversible input')
                require(
                    (tmp / 'image.packet').read_bytes() == (tmp / 'rust.packet').read_bytes(),
                    'different HT payloads',
                )
                try:
                    got = pixels('rust', 'ffmpeg')
                    require(got == ref == raw, 'incorrect FFmpeg reconstruction')
                    status = 'ok'
                except RuntimeError as err:
                    if 'unverified FFmpeg HTJ2K reconstruction' not in str(err) or ref == raw:
                        raise
                    status = 'rejected-divergent'
            else:
                require(encoder == 'rejected-zero', 'unsupported zero-level encoding')
                status = 'not-tested'
            return [
                w,
                h,
                [400, 420, 422, 444][c],
                b,
                levels,
                (tmp / 'image').stat().st_size,
                encoder,
                status,
                *metrics(opj, raw, b),
                *metrics(ref, raw, b),
            ]

    with ThreadPoolExecutor(max_workers=2) as pool:
        rows = list(pool.map(compare, product([(65, 47), (96, 64)], range(4), [8, 10, 12], range(6))))
    save(
        work,
        'j2k-levels',
        'width height chroma depth levels ref_bytes rust_encode rust_ffmpeg ref_openjpeg_max_abs ref_openjpeg_psnr ref_ffmpeg_max_abs ref_ffmpeg_psnr',
        rows,
        check,
    )
    print('HT reversible', len(rows), 'settings', sum(r[7] == 'ok' for r in rows), 'exact with FFmpeg')


def run(work, check):
    require(sys.byteorder == 'little', 'reference planes are native little endian')
    tools = {'rust': work / 'j2k-worker', 'libheif': work / 'j2k-reference'}
    suites = []
    for name in [
        'jpeg2000',
        'encode_jpeg2000',
        'encode_htj2k',
        'jpeg2000_openjpeg_grid_limit',
        'jpeg2000_signed_components',
    ]:
        suite = ElementTree.parse(work / 'results' / f'{name}.xml').getroot().find('testsuite')
        require(all(suite.get(k) == '0' for k in ('failures', 'errors', 'skipped')), name)
        suites.append([name, len(suite.findall('testcase')), int(suite.get('tests'))])
    rows = []
    sizes = []
    with TemporaryDirectory(dir=work) as d:
        tmp = Path(d)
        require(
            set(invoke(tmp, tools['libheif']).splitlines())
            == {f'{codec} {plugin}' for codec, plugin in product(['j2k', 'ht'], READERS)},
            'reference plugins',
        )
        print(invoke(tmp, tools['rust']), flush=True)

        def compare(scenario):
            codec, (kind, w, h), c, b, mode = scenario
            with TemporaryDirectory(dir=tmp) as job:
                try:
                    return case(Path(job), tools, codec, kind, w, h, c, b, mode)
                except Exception:
                    print('failed', scenario, flush=True)
                    raise

        scenarios = [
            s
            for s in product(
                ['j2k', 'ht'],
                [('still', 65, 47), ('still', 96, 64), ('movie', 96, 64), ('single', 96, 64)],
                range(4),
                [8, 10, 12],
                ['lossless', 'lossy'],
            )
            if s[0] == 'ht' or s[1][0] != 'single'
        ]
        with ThreadPoolExecutor(max_workers=2) as pool:
            for result, size in pool.map(compare, scenarios):
                rows.extend(result)
                if size is not None:
                    sizes.append(size)
    base = 'codec kind width height chroma depth mode '
    save(
        work,
        'j2k-interop',
        base
        + 'writer decoder frames seeks rust_status libheif_mode libheif_max_abs libheif_psnr source_max_abs source_psnr openjpeg_max_abs openjpeg_psnr ref_source_max_abs ref_source_psnr',
        rows,
        check,
    )
    save(
        work,
        'j2k-encoding',
        base + 'rust_bytes libheif_bytes rust_packet_bytes libheif_packet_bytes same_packets',
        sizes,
        check,
    )
    save(work, 'j2k-upstream', 'suite cases assertions', suites, check)
    print(
        len(rows),
        'paired reads',
        len(sizes),
        'encoder comparisons',
        sum(r[10] for r in rows),
        'seeks',
        flush=True,
    )
    sweep(work, tools, check)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/j2k')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    run(args.work.resolve(), args.check)
