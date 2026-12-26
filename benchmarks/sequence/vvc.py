#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read HEIF/VVC items and tracks with two independent decoder plugins."""

import argparse
import os
from concurrent.futures import ThreadPoolExecutor
from fractions import Fraction
from itertools import product
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from avc import CHROMA, normalize, pictures
from interop import ROOT, require
from j2k import invoke, source, metrics
from profiles import save

READERS = ('vvdec', 'ffmpeg')
VFR = (100, 250, 400, 33, 71, 102, 203, 478, 51, 61)
CLOCKS = {'single': (0,), 'vfr': VFR[:4], 'cfr': (100,) * len(VFR), 'variable': VFR}
KEY = 'encoder kind width height chroma depth quality gop clock '


def cases():
    for codec, c, b in [
        ('vvenc', 0, 8),
        ('vvenc', 1, 8),
        ('vvenc', 0, 10),
        ('vvenc', 1, 10),
        ('uvg266', 0, 8),
        ('uvg266', 1, 8),
    ]:
        for quality in ('default', '70'):
            yield codec, 'still', 128, 128, c, b, quality, 'intra', 'single'
        for gop in ('intra', 'p'):
            yield codec, 'movie', 128, 128, c, b, '70', gop, 'vfr'
    for b in [8, 10]:
        yield 'vvenc', 'movie', 128, 128, 1, b, '70', 'b', 'cfr'


def encode(tmp, tool, name, case, times=None):
    codec, kind, w, h, c, b, quality, gop, clock = case
    if times is None:
        times = CLOCKS[clock]
    raw = b''.join(source(w, h, c, b, i) for i in range(len(times)))
    (tmp / 'raw').write_bytes(raw)
    args = [','.join(map(str, times)), 2, gop, 0] if kind == 'movie' else []
    invoke(tmp, tool, 'encode', kind, codec, w, h, c, b, quality, name, *args, timeout=180)
    return raw


def inspect(tmp, rs, kind, name):
    meta = invoke(tmp, rs, 'inspect', kind, name)
    index = [tuple(map(int, row.split())) for row in (tmp / (name + '.index')).read_text().splitlines()]
    require(index and index[0][4] == index[0][5] == 1, 'missing initial sync or IRAP')
    require(all(not r[4] or r[5] for r in index), 'false sync point')
    return meta, index


def slices(buf):
    out = []
    while buf:
        n = struct.unpack_from('>I', buf)[0]
        require(2 < n <= len(buf) - 4, 'VVC length')
        if (buf[5] >> 3) <= 11:
            out.append(buf[4 : 4 + n])
        buf = buf[4 + n :]
    require(out, 'no VCL')
    return out


def elementary(tmp, name, mono=False):
    # No colour conversion or frame rate adjustment. Compare FFmpeg's native bytes.
    p = subprocess.run(
        [
            'ffmpeg',
            '-nostdin',
            '-loglevel',
            'error',
            '-threads',
            '1',
            '-f',
            'vvc',
            '-i',
            name + '.h266',
            '-fps_mode',
            'passthrough',
            '-threads',
            '1',
            *(['-vf', 'extractplanes=y'] if mono else []),
            '-f',
            'rawvideo',
            '-',
        ],
        cwd=tmp,
        timeout=30,
        capture_output=True,
        check=True,
    )
    require(not p.stderr, p.stderr.decode())
    return p.stdout


def sps_rate(tmp, name):
    # Parse the encoder's nominal frame rate independently of the MP4 timeline.
    trace = subprocess.run(
        [
            'ffmpeg',
            '-nostdin',
            '-hide_banner',
            '-f',
            'vvc',
            '-i',
            name + '.h266',
            '-c:v',
            'copy',
            '-bsf:v',
            'trace_headers',
            '-f',
            'null',
            '-',
        ],
        cwd=tmp,
        timeout=30,
        capture_output=True,
        check=True,
        text=True,
    ).stderr

    def field(key):
        values = {
            int(row.split()[-1])
            for row in trace.splitlines()
            if '[trace_headers ' in row and key in row.split()
        }
        require(len(values) == 1 and min(values) > 0, f'bad VVC SPS {key}: {values}')
        return values.pop()

    rate = Fraction(field('time_scale'), field('num_units_in_tick'))
    return f'{rate.numerator}/{rate.denominator}'


def compare(tmp, tools, case):
    codec, kind, w, h, c, b, quality, gop, clock = case
    movie = kind == 'movie'
    times = CLOCKS[clock]
    plays = 2 if movie else 1
    key = [codec, kind, w, h, CHROMA[c], b, quality, gop, clock]
    rs, ref = tools.values()
    rows = []
    rates = {}
    writes = {}
    for writer, tool in tools.items():
        try:
            raw = encode(tmp, tool, writer, case)
        except RuntimeError as exc:
            require(
                writer == 'libheif' and b == 10 and 'Bit depth not supported by vvenc' in str(exc), str(exc)
            )
            continue
        meta, index = inspect(tmp, rs, kind, writer)
        if movie:
            require(meta.strip() == 'timescale 1000', 'media clock')
        require(len(index) == len(times) and all(s[-1] == 4 for s in index), 'sample count or prefix')
        for _, rank, pts, dt, *_ in index:
            require((pts, dt) == (sum(times[:rank]), times[rank]), f'presentation times {index}')
        reordered = sum(s[0] != s[1] for s in index)
        require(bool(reordered) == (gop == 'b'), 'unexpected reorder')
        cli = elementary(tmp, writer, c == 0)
        require(len(cli) == len(raw), f'CLI pixels {len(cli)} vs {len(raw)}')
        if movie and codec == 'uvg266':
            rates[writer] = sps_rate(tmp, writer)
            if writer == 'rust':
                require(Fraction(rates[writer]) == Fraction(1000, times[0]), 'uvg266 SPS rate')
        err, psnr = metrics(cli, raw, b)
        for plugin in READERS:
            actual = pictures(tmp, rs, kind, plugin, writer)
            require(
                [hdr for hdr, _ in actual] == [(w, h, c, b, dt) for dt in times] * plays, 'visible frames'
            )
            data = b''.join(buf for _, buf in actual)
            require(
                data == cli * plays,
                f'{plugin} FFmpeg elementary discrepancy {metrics(data, cli * plays, b)}',
            )
            oracle = pictures(tmp, ref, kind, plugin, writer)
            require(
                normalize(oracle, c) == actual, f'libheif {plugin} disagreement {[f[0] for f in oracle]}'
            )
            rows.append(
                [
                    *key,
                    writer,
                    plugin,
                    len(actual),
                    len(actual) * 2 if movie else 0,
                    sum(s[4] for s in index),
                    reordered,
                    'same',
                    0,
                    0,
                    err,
                    psnr,
                ]
            )
        writes[writer] = (
            (tmp / writer).stat().st_size,
            (tmp / (writer + '.packet')).read_bytes(),
            cli,
            psnr,
        )
    size, packet, pixels, psnr = writes['rust']
    other = ['unsupported-depth', '', '', '', '', '', '', '']
    if 'libheif' in writes:
        n, q, data, ref_psnr = writes['libheif']
        other = [
            'ok',
            n,
            len(q),
            int(packet == q),
            int(slices(packet) == slices(q)),
            metrics(pixels, data, b)[0],
            ref_psnr,
            size - n,
        ]
    return rows, [*key, size, len(packet), psnr, *other, rates.get('rust', ''), rates.get('libheif', '')]


def suite(work, tools, check):
    def run(case):
        with TemporaryDirectory(dir=work) as tmp:
            try:
                return compare(Path(tmp), tools, case)
            except Exception as e:
                raise RuntimeError(f'{case}: {e}') from e

    with ThreadPoolExecutor(max_workers=2) as pool:
        pairs = list(pool.map(run, cases()))
    rows = [row for reads, _ in pairs for row in reads]
    save(
        work,
        'vvc-interop',
        KEY
        + 'writer decoder frames seeks sync reordered timing libheif_max_abs ffmpeg_max_abs source_max_abs psnr',
        rows,
        check,
    )
    save(
        work,
        'vvc-encoding',
        KEY
        + 'rust_bytes rust_packet_bytes rust_psnr libheif libheif_bytes libheif_packet_bytes same_packets same_slices cross_max_abs libheif_psnr delta_bytes rust_sps_fps libheif_sps_fps',
        [r for _, r in pairs],
        check,
    )
    print(
        len(rows),
        'paired reads',
        len(pairs),
        'encodes',
        sum(r[11] for r in rows),
        'frames',
        sum(r[12] for r in rows),
        'seeks',
    )


def upstream(work):
    for name in [
        'vvc_sps',
        'sequence_vvc_decoder_latency',
        'sequence_mixed_frame_size',
        'coded_picture_count',
    ]:
        result = ElementTree.parse(work / 'results' / (name + '.xml')).find('testsuite')
        require(
            result is not None and all(result.get(k) == '0' for k in ('skipped', 'errors', 'failures')),
            name,
        )
        cases = result.findall('testcase')
        require(cases and int(result.get('tests')) > 0, name)
        yield name, len({c.get('name').split('/')[0] for c in cases}), len(cases), result.get('tests')


def latency(tmp, tools):
    # Use libheif's default encoder and track options, exactly like sequence_vvc_decoder_latency.cc.
    rs, ref = tools.values()
    invoke(tmp, ref, 'latency', 'gray', timeout=180)
    meta, index = inspect(tmp, rs, 'movie', 'gray')
    require(meta.strip() == 'timescale 90000', 'latency clock')
    require(len(index) == 48 and all(s[3] == 1 for s in index), 'latency samples')
    data = elementary(tmp, 'gray')
    for plugin, threads in [('vvdec', 32), ('vvdec', 1), ('ffmpeg', 1), ('ffmpeg', 4)]:
        for tool in [ref, rs]:
            invoke(tmp, tool, 'decode', 'rgb-movie', plugin, 'gray', tool.name + '.rgb', threads)
            mode = 'movie' if tool == ref else 'sequential'
            invoke(tmp, tool, 'decode', mode, plugin, 'gray', tool.name + '.yuv', threads)
        a, b = [(tmp / (t.name + '.rgb')).read_bytes() for t in [ref, rs]]
        require(len(a) == len(b) == 48 * 64 * 64 * 3 and a == b, 'RGB latency')
        y, z = [(tmp / (t.name + '.yuv')).read_bytes() for t in [ref, rs]]
        require(y == z and len(y) == 48 * (20 + 6144), 'native latency')
        step = 6164
        require(
            all(struct.unpack_from('<5I', y, i * step) == (64, 64, 1, 8, 1) for i in range(48)),
            'latency dimensions and duration',
        )
        require(
            b''.join(y[i * step + 20 : (i + 1) * step] for i in range(48)) == data, 'latency elementary'
        )
        yield plugin, threads, 48, len(a), len(data), 0, 0, 'same', 'eof'


def prefixes(tmp, tools):
    rs, ref = tools.values()
    (tmp / 'raw').write_bytes(bytes([128]) * (128 * 128 * 3 // 2))
    invoke(tmp, rs, 'encode', 'still', 'vvenc', 128, 128, 1, 8, 70, 'flat')
    for kind, size in product(['still', 'movie'], [1, 2, 4]):
        invoke(tmp, rs, 'reframe', 'flat', size, 'image', kind)
        for plugin in READERS:
            actual = pictures(tmp, rs, kind, plugin, 'image')
            require(
                len(actual) == 1 and actual[0][1] == pictures(tmp, rs, 'still', plugin, 'flat')[0][1],
                'prefix changed pixels',
            )
            try:
                other = pictures(tmp, ref, kind, plugin, 'image')
            except RuntimeError as exc:
                require(size != 4 and 'NAL unit size is invalid' in str(exc), str(exc))
                status = 'rejected-length'
            else:
                require(actual == other, 'reference prefix mismatch')
                status = 'same'
            yield kind, size, plugin, 'same', status


def aperture(tmp, tools):
    rs, ref = tools.values()
    w, h = 65, 47
    for codec, b in [('vvenc', 8), ('vvenc', 10), ('uvg266', 8)]:
        for writer, tool in tools.items():
            if writer == 'libheif' and b == 10:
                continue
            raw = encode(tmp, tool, writer, (codec, 'still', w, h, 1, b, '70', 'intra', 'single'))
            for plugin in READERS:
                actual = pictures(tmp, rs, 'still', plugin, writer)
                require(actual == pictures(tmp, ref, 'still', plugin, writer), 'reference clap')
                require([hdr for hdr, _ in actual] == [(w, h, 1, b, 0)], 'clap geometry')
                yield codec, writer, w, h, b, plugin, len(raw), *metrics(actual[0][1], raw, b), 0


def switch(tmp, tools):
    rs, ref = tools.values()
    times = VFR[:4]
    encode(tmp, rs, 'a', ('vvenc', 'movie', 128, 128, 1, 8, '70', 'p', 'vfr'))
    for second, depth in [('uvg266', 8), ('vvenc', 10), ('hevc', 8)]:
        if second != 'hevc':
            encode(tmp, rs, 'other', (second, 'movie', 192, 128, 1, depth, '70', 'intra', 'vfr'))
        else:
            (tmp / 'raw').write_bytes(b''.join(source(192, 64, 1, 8, i) for i in range(3)))
            invoke(tmp, rs, 'hevc', 192)
        invoke(tmp, rs, 'join', 'a', 'hevc' if second == 'hevc' else 'other', 'joined')
        for plugin in READERS:
            a = pictures(tmp, rs, 'movie', plugin, 'a')[: len(times)]
            if second != 'hevc':
                middle = pictures(tmp, rs, 'movie', plugin, 'other')[: len(times)]
            else:
                middle = [((192, 64, 1, 8, dt), source(192, 64, 1, 8, i)) for i, dt in enumerate(times[:3])]
            expected = (a + middle + a) * 2
            actual = pictures(tmp, rs, 'mixed', plugin, 'joined')
            require(actual == expected, 'mixed segments')
            if second != 'hevc':
                require(pictures(tmp, rs, 'movie', plugin, 'joined') == expected, 'VVC description switch')
            ref_plugin = 'ffmpeg' if second == 'hevc' else plugin
            other = pictures(tmp, ref, 'movie', ref_plugin, 'joined')
            require(other == actual, 'switch with libheif')
            yield second, depth, plugin, ref_plugin, len(actual), 2 * len(actual), 'same'


def reorder(tmp, tools):
    rs, ref = tools.values()
    for clock in ['cfr', 'variable']:
        times = CLOCKS[clock]
        for writer, tool in tools.items():
            encode(tmp, tool, writer, ('vvenc', 'movie', 128, 128, 1, 8, '70', 'b', clock))
            # Demux the raw packet PTS independently. A malformed edit may
            # prevent Rust from constructing any presentation timeline.
            probe = subprocess.check_output(
                [
                    'ffprobe',
                    '-v',
                    'error',
                    '-ignore_editlist',
                    '1',
                    '-show_entries',
                    'packet=pts',
                    '-of',
                    'csv=p=0',
                    writer,
                ],
                cwd=tmp,
                timeout=30,
            )
            pts = [int(x) for x in probe.splitlines()]
            require(len(pts) == len(times) and pts != sorted(pts), 'missing reorder')
            correct = sorted(pts) == [sum(times[:i]) for i in range(len(times))]
            require(correct == (writer != 'libheif' or clock != 'variable'), 'PTS')
            if correct:
                _, index = inspect(tmp, rs, 'movie', writer)
                require(pts == [r[2] for r in index], 'container PTS')
            else:
                subprocess.run(
                    [
                        'ffmpeg',
                        '-nostdin',
                        '-v',
                        'error',
                        '-y',
                        '-ignore_editlist',
                        '1',
                        '-i',
                        writer,
                        '-map',
                        '0:v:0',
                        '-c',
                        'copy',
                        '-bsf:v',
                        'vvc_mp4toannexb',
                        '-f',
                        'vvc',
                        writer + '.h266',
                    ],
                    cwd=tmp,
                    check=True,
                    timeout=30,
                )
            data = elementary(tmp, writer)
            for plugin in READERS:
                baseline = pictures(tmp, ref, 'movie', plugin, writer)
                dt = [h[-1] for h, _ in baseline]
                require(
                    sorted(dt) == sorted(times * 2) and (dt == list(times * 2)) == correct,
                    'duration set or order',
                )
                require(b''.join(buf for _, buf in baseline) == data * 2, 'reference pixels')
                try:
                    actual = pictures(tmp, rs, 'movie', plugin, writer)
                except RuntimeError as exc:
                    require(
                        not correct and 'edit outside media' in str(exc) and 'returned 1 ' in str(exc),
                        str(exc),
                    )
                    require((tmp / 'decoded').stat().st_size == 0, 'unexpected partial delivery')
                    status = 'rejected-edit'
                else:
                    require(correct and actual == baseline, 'unverified order')
                    status = 'same'
                yield (
                    writer,
                    clock,
                    plugin,
                    ' '.join(map(str, times)),
                    ' '.join(map(str, pts)),
                    ' '.join(map(str, dt[: len(times)])),
                    status,
                    0,
                )


def lossless(tmp, tools):
    rs, ref = tools.values()
    for codec in ['vvenc', 'uvg266']:
        case = (codec, 'still', 128, 128, 1, 8, 'lossless', 'intra', 'single')
        for writer, tool in tools.items():
            try:
                raw = encode(tmp, tool, writer, case)
            except RuntimeError as exc:
                require(
                    writer == 'rust'
                    and 'returned 1 Error: Unsupported("lossless VVC encoding")' in str(exc),
                    str(exc),
                )
                yield codec, writer, 'unsupported', '', '', '', ''
                continue
            for plugin in READERS:
                if codec == 'uvg266' and writer == 'libheif':
                    # 0.8.1 accepts the lossless flag but produces no usable frame.
                    for reader in [rs, ref]:
                        try:
                            pictures(tmp, reader, 'still', plugin, writer)
                        except RuntimeError as exc:
                            reason = (
                                f'Decode({plugin.title()})'
                                if reader == rs
                                else '7/0 Decoder plugin generated an error'
                            )
                            require('returned 1 ' in str(exc) and reason in str(exc), str(exc))
                            require((tmp / 'decoded').stat().st_size == 0, 'partial lossless output')
                        else:
                            raise RuntimeError(
                                'uvg266 lossless result changed, verify exact reconstruction'
                            )
                    yield codec, writer, 'rejected', plugin, (tmp / writer).stat().st_size, '', ''
                    continue
                actual = pictures(tmp, rs, 'still', plugin, writer)
                other = pictures(tmp, ref, 'still', plugin, writer)
                require(actual == other and len(actual) == 1, 'lossless readback')
                err, psnr = metrics(actual[0][1], raw, 8)
                require(not err or writer == 'libheif', 'false lossless')
                yield (
                    codec,
                    writer,
                    'lossy' if err else 'lossless',
                    plugin,
                    (tmp / writer).stat().st_size,
                    err,
                    psnr,
                )


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=ROOT / 'target/vvc')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    work = args.work.resolve()
    require(sys.byteorder == 'little', 'little-endian samples')
    lib = str(work / 'deps/lib')
    os.environ['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, [lib, os.getenv('LD_LIBRARY_PATH')]))
    tools = {'rust': work / 'vvc-worker', 'libheif': work / 'vvc-reference'}
    for tool in tools.values():
        print(invoke(work, tool), end='')
    save(work, 'vvc-upstream', 'suite roots executions assertions', list(upstream(work)), args.check)
    for name, func, columns in [
        (
            'latency',
            latency,
            'decoder requested_threads frames rgb_bytes plane_bytes rgb_max_abs native_max_abs timing end',
        ),
        ('lengths', prefixes, 'kind prefix decoder rust libheif'),
        (
            'aperture',
            aperture,
            'encoder writer width height depth decoder plane_bytes source_max_abs source_psnr libheif_max_abs',
        ),
        ('switch', switch, 'middle depth decoder libheif_decoder frames seeks result'),
        (
            'reorder',
            reorder,
            'writer clock decoder durations packet_pts libheif_durations rust_status libheif_max_abs',
        ),
        ('lossless', lossless, 'encoder writer status decoder bytes max_abs psnr'),
    ]:
        with TemporaryDirectory(dir=work) as td:
            rows = list(func(Path(td), tools))
            save(work, 'vvc-' + name, columns, rows, args.check)
            print(name, len(rows), flush=True)
    suite(work, tools, args.check)


if __name__ == '__main__':
    main()
