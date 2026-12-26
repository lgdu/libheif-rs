#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native AVC pictures and presentation times with libheif and FFmpeg."""

import argparse
import os
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from interop import ROOT, require
from j2k import invoke, source, metrics
from profiles import save

VFR = (100, 250, 400, 33, 71, 102, 203, 478, 51, 61)
CFR = (100,) * len(VFR)
WRITERS = ('rust', 'libheif')
CHROMA = ('400', '420', '422', '444')


def cases():
    for c, b in product(range(4), (8, 10)):
        for mode in ('default', '70', 'lossless'):
            yield 'still', 96, 64, c, b, mode, 'intra', 'single'
        for gop, clock in [('intra', 'vfr'), ('p', 'vfr'), ('b', 'cfr')]:
            yield 'movie', 96, 64, c, b, '70', gop, clock
    yield 'movie', 96, 64, 1, 8, '70', 'b-safe', 'cfr'
    for b in (8, 10):
        yield 'still', 130, 98, 1, b, '70', 'intra', 'single'
        yield 'movie', 130, 98, 1, b, 'lossless', 'p', 'vfr'


def pictures(tmp, tool, kind, plugin, file):
    invoke(tmp, tool, 'decode', kind, plugin, file, 'decoded')
    data = (tmp / 'decoded').read_bytes()
    result = []
    while data:
        w, h, c, b, d = struct.unpack_from('<5I', data)
        require(0 < w <= 8192 and 0 < h <= 8192 and c < 4 and b in (8, 10), 'unexpected geometry')
        size = (
            w * h + (2 * ((w + 1) // 2 if c < 3 else w) * ((h + 1) // 2 if c == 1 else h) if c else 0)
        ) * (1 if b == 8 else 2)
        require(len(data) >= 20 + size, 'truncated frame')
        result.append(((w, h, c, b, d), data[20 : 20 + size]))
        data = data[20 + size :]
    return result


def normalize(ref, c):
    # FFmpeg through libheif exposes neutral Cb/Cr for monochrome AVC.
    # Verify all added samples before retaining the signalled plane.
    out = []
    for (w, h, fmt, b, dt), buf in ref:
        if not c and fmt == 1:
            k = w * h * (1 if b == 8 else 2)
            neutral = (1 << (b - 1)).to_bytes(1 if b == 8 else 2, 'little')
            require(buf[k:] == neutral * (w * h // 2), 'non-neutral monochrome padding')
            fmt = 0
            buf = buf[:k]
        out.append(((w, h, fmt, b, dt), buf))
    return out


def vcl(packet):
    out = []
    while packet:
        n = struct.unpack_from('>I', packet)[0]
        require(0 < n <= len(packet) - 4, 'NAL bounds')
        if (packet[4] & 31) in (1, 5):
            out.append(packet[4 : 4 + n])
        packet = packet[4 + n :]
    require(out, 'no slices')
    return out


def elementary(tmp, path, c, b):
    # Take the luma plane verbatim for monochrome. Some decoders add neutral U/V planes.
    p = subprocess.run(
        [
            'ffmpeg',
            '-nostdin',
            '-loglevel',
            'error',
            '-threads',
            '1',
            '-f',
            'h264',
            '-i',
            path + '.h264',
            '-fps_mode',
            'passthrough',
            '-threads',
            '1',
            *(['-vf', 'extractplanes=y'] if not c else []),
            '-f',
            'rawvideo',
            '-',
        ],
        cwd=tmp,
        capture_output=True,
        check=True,
        timeout=20,
    )
    require(not p.stderr, p.stderr.decode())
    return p.stdout


def one(tmp, tools, case):
    kind, w, h, c, b, mode, gop, clock = case
    movie = kind == 'movie'
    times = {'single': (0,), 'vfr': VFR, 'cfr': CFR}[clock]
    plays = 2 if movie else 1
    raw = b''.join(source(w, h, c, b, i) for i in range(len(times)))
    (tmp / 'raw').write_bytes(raw)
    expected = [(w, h, c, b, dt) for dt in times] * plays
    key = [kind, w, h, CHROMA[c], b, mode, gop, clock]
    writes = {}
    rows = []
    for writer in WRITERS:
        invoke(
            tmp,
            tools[writer],
            'encode',
            kind,
            gop,
            w,
            h,
            c,
            b,
            mode,
            writer,
            ','.join(map(str, times)),
            plays,
            6,
        )
        invoke(tmp, tools['rust'], 'inspect', kind, writer)
        index = [
            tuple(map(int, line.split())) for line in (tmp / (writer + '.index')).read_text().splitlines()
        ]
        require(len(index) == len(times), 'sample count')
        reorder = sum(s[0] != s[1] for s in index)
        idrs = [s[0] for s in index if s[5]]
        require(all(s[4] == s[5] and s[6] == 4 for s in index), 'sync or length')
        require(idrs and idrs[0] == 0 and (not movie or len(idrs) > 1), 'missing IDR')
        require((reorder > 0) == (gop in ('b', 'b-safe')), 'reorder')
        for _, rank, pts, dt, *_ in index:
            require((pts, dt) == (sum(times[:rank]), times[rank]), f'wrong display clock {index}')
        cli = elementary(tmp, writer, c, b)
        plugins = ['ffmpeg']
        if b == 8 and (c == 1 or (c == 0 and gop == 'intra')) and mode != 'lossless' and gop != 'b':
            plugins += ['openh264']
        for plugin in plugins:
            actual = pictures(tmp, tools['rust'], kind, plugin, writer)
            require([x[0] for x in actual] == expected, 'rust times or shape')
            pixels = b''.join(x[1] for x in actual)
            require(pixels == cli * plays, 'FFmpeg elementary stream mismatch')
            err, psnr = metrics(pixels[: len(raw)], raw, b)
            if mode == 'lossless':
                require(err == 0, 'lost samples')
            reference = pictures(tmp, tools['libheif'], kind, plugin, writer)
            require(normalize(reference, c) == actual, f'libheif mismatch {[f[0] for f in reference]}')
            layout = 'neutral-420' if reference[0][0][2] != c else 'same'
            rows.append(
                [
                    *key,
                    writer,
                    plugin,
                    len(actual),
                    len(actual) * 2 if movie else 0,
                    len(idrs),
                    reorder,
                    layout,
                    'same',
                    0,
                    0,
                    err,
                    psnr,
                ]
            )
        writes[writer] = ((tmp / writer).stat().st_size, (tmp / (writer + '.packet')).read_bytes(), cli)
    (rs, rp, rv), (ls, lp, lv) = writes.values()
    require(vcl(rp) == vcl(lp) and rv == lv, 'writer reconstruction or slices differ')
    return rows, [
        *key,
        rs,
        ls,
        len(rp),
        len(lp),
        int(rp == lp),
        int(vcl(rp) == vcl(lp)),
        metrics(rv, lv, b)[0],
        metrics(rv, raw, b)[1],
        metrics(lv, raw, b)[1],
    ]


def suite(work, tools, check):
    def run(case):
        with TemporaryDirectory(dir=work) as td:
            try:
                return one(Path(td), tools, case)
            except Exception as exc:
                raise RuntimeError(f'{case}: {exc}') from exc

    with ThreadPoolExecutor(max_workers=2) as pool:
        pairs = list(pool.map(run, cases()))
    reads = [r for rows, _ in pairs for r in rows]
    key = 'kind width height chroma depth mode gop clock '
    save(
        work,
        'avc-interop',
        key
        + 'writer decoder frames seeks idrs reordered libheif_layout timing libheif_max_abs ffmpeg_max_abs source_max_abs source_psnr',
        reads,
        check,
    )
    save(
        work,
        'avc-encoding',
        key
        + 'rust_bytes libheif_bytes rust_packet_bytes libheif_packet_bytes same_packets same_slices cross_max_abs rust_psnr libheif_psnr',
        [w for _, w in pairs],
        check,
    )
    print(len(reads), 'paired reads', len(pairs), 'encodes', sum(r[11] for r in reads), 'seeks')


def encode_movie(tmp, worker, name, w=96, b=8, gop='b', times=VFR):
    raw = b''.join(source(w, 64, 1, b, i) for i in range(len(times)))
    (tmp / 'raw').write_bytes(raw)
    invoke(tmp, worker, 'encode', 'movie', gop, w, 64, 1, b, '70', name, ','.join(map(str, times)), 2, 6)
    return raw


def still_checks(tmp, tools):
    rs, ref = tools.values()
    for b in [8, 10]:
        raw = source(96, 64, 1, b, 0)
        (tmp / 'raw').write_bytes(raw)
        for tool, mode in [(ref, 'default'), (ref, 'flag'), (ref, 'lossless'), (rs, 'lossless')]:
            name = 'rs' if tool == rs else mode
            invoke(tmp, tool, 'encode', 'still', 'intra', 96, 64, 1, b, mode, name)
            if mode == 'flag':
                require(
                    (tmp / name).read_bytes() == (tmp / 'default').read_bytes(), 'lossless flag changed'
                )
            actual = pictures(tmp, rs, 'still', 'ffmpeg', name)
            require(
                actual == pictures(tmp, ref, 'still', 'ffmpeg', name) and len(actual) == 1, 'flag interop'
            )
            err, psnr = metrics(actual[0][1], raw, b)
            require((err == 0) == (mode == 'lossless'), 'lossless status')
            yield 'rust' if tool == rs else 'libheif', b, mode, (tmp / name).stat().st_size, err, psnr


def aperture(tmp, tools):
    rs, ref = tools.values()
    w, h = 65, 47
    for b in [8, 10]:
        raw = source(w, h, 1, b, 0)
        (tmp / 'raw').write_bytes(raw)
        for mode in ('70', 'lossless'):
            decoded = None
            for writer, tool in tools.items():
                invoke(tmp, tool, 'encode', 'still', 'intra', w, h, 1, b, mode, writer)
                for plugin in ['ffmpeg', 'openh264'] if b == 8 and mode != 'lossless' else ['ffmpeg']:
                    actual = pictures(tmp, rs, 'still', plugin, writer)
                    require(actual == pictures(tmp, ref, 'still', plugin, writer), 'clap mismatch')
                    require(len(actual) == 1 and actual[0][0] == (w, h, 1, b, 0), 'clap dimensions')
                    require(decoded is None or decoded == actual, 'clap changed across writers')
                    decoded = actual
                    err = metrics(actual[0][1], raw, b)[0]
                    require(mode != 'lossless' or not err, 'lossless crop')
                    yield writer, w, h, b, mode, plugin, len(actual[0][1]), err, 0


def prefixes(tmp, tools):
    rs, ref = tools.values()
    (tmp / 'raw').write_bytes(bytes([128]) * (96 * 64 * 3 // 2))
    invoke(tmp, rs, 'encode', 'still', 'intra', 96, 64, 1, 8, 70, 'flat')
    for kind, size in product(['still', 'movie'], [1, 2, 4]):
        invoke(tmp, rs, 'reframe', 'flat', size, 'image', kind)
        for plugin in ('ffmpeg', 'openh264'):
            actual = pictures(tmp, rs, kind, plugin, 'image')
            require(
                len(actual) == 1 and actual[0][1] == pictures(tmp, rs, 'still', plugin, 'flat')[0][1],
                'prefix changed pixels',
            )
            try:
                refpics = pictures(tmp, ref, kind, plugin, 'image')
            except RuntimeError as exc:
                require(size != 4 and 'NAL unit size is invalid' in str(exc), str(exc))
                status = 'rejected-length'
            else:
                require(actual == refpics, 'reference prefix mismatch')
                status = 'same'
            yield kind, size, plugin, 'same', status


def switch(tmp, tools):
    rs, ref = tools.values()
    # Each run was encoded and checked independently before remuxing.
    for second, depth in [('avc', 8), ('avc', 10), ('hevc', 8)]:
        encode_movie(tmp, rs, 'a', gop='p', times=VFR[:4])
        if second == 'avc':
            encode_movie(tmp, rs, 'other', 128, depth, gop='b' if depth == 10 else 'p')
        else:
            (tmp / 'raw').write_bytes(b''.join(source(128, 64, 1, 8, i) for i in range(3)))
            invoke(tmp, rs, 'hevc', 128)
        invoke(tmp, rs, 'join', 'a', 'other' if second == 'avc' else 'hevc', 'joined')
        for plugin in ['ffmpeg', 'openh264'] if depth == 8 else ['ffmpeg']:
            a = pictures(tmp, rs, 'movie', plugin, 'a')[:4]
            if second == 'avc':
                middle = pictures(tmp, rs, 'movie', plugin, 'other')[: len(VFR)]
            else:
                middle = [((128, 64, 1, 8, dt), source(128, 64, 1, 8, i)) for i, dt in enumerate(VFR[:3])]
            expected = (a + middle + a) * 2
            actual = pictures(tmp, rs, 'mixed', plugin, 'joined')
            require(actual == expected, 'mixed track order or output')
            if second == 'avc':
                require(pictures(tmp, rs, 'movie', plugin, 'joined') == expected, 'AVC description switch')
            # Upstream can request only one decoder ID for the whole track.
            reference_plugin = 'ffmpeg' if second == 'hevc' else plugin
            reference = pictures(tmp, ref, 'movie', reference_plugin, 'joined')
            require(reference == actual, 'reference switch')
            yield second, depth, plugin, reference_plugin, len(actual), len(actual) * 2, 'same'


def reordered(tmp, tools):
    rs, ref = tools.values()
    for b, gop, clock in [(8, g, c) for g, c in product(('b', 'b-safe'), ('cfr', 'vfr'))] + [
        (10, 'b', 'vfr')
    ]:
        times = CFR if clock == 'cfr' else VFR
        # Encoder reconstruction is written only inside the temporary directory.
        raw = encode_movie(tmp, ref, 'baseline', b=b, gop=gop, times=times)
        if b == 8:
            (tmp / 'recon.yuv').unlink(missing_ok=True)
            subprocess.run(
                [
                    ref,
                    'encode',
                    'movie',
                    gop,
                    '96',
                    '64',
                    '1',
                    '8',
                    '70',
                    'dump',
                    ','.join(map(str, times)),
                    '2',
                    '6',
                ],
                cwd=tmp,
                check=True,
                capture_output=True,
                env={**os.environ, 'AVC_COMPARE_RECONSTRUCTION': '1'},
                timeout=30,
            )
            require((tmp / 'dump').read_bytes() == (tmp / 'baseline').read_bytes(), 'dump affected stream')
        for writer in WRITERS:
            encode_movie(tmp, tools[writer], writer, b=b, gop=gop, times=times)
            invoke(tmp, rs, 'inspect', 'movie', writer)
            cli = elementary(tmp, writer, 1, b)
            require(len(cli) == len(raw), 'FFmpeg drain')
            if b == 8:
                require((tmp / 'recon.yuv').read_bytes() == cli, 'not x264 reconstruction')
            index = [
                tuple(map(int, r.split())) for r in (tmp / (writer + '.index')).read_text().splitlines()
            ]
            require(len(index) == len(times), 'sample count')
            pts = [r[2] for r in index]
            probed = subprocess.check_output(
                ['ffprobe', '-loglevel', 'error', '-show_entries', 'packet=pts', '-of', 'csv=p=0', writer],
                cwd=tmp,
                timeout=10,
            )
            require(pts == list(map(int, probed.splitlines())), 'ffprobe packet timestamps')
            correct = sorted(pts) == [sum(times[:i]) for i in range(len(times))]
            require(correct or (writer == 'libheif' and clock == 'vfr'), 'PTS')
            for plugin in ['ffmpeg', 'openh264'] if b == 8 else ['ffmpeg']:
                reference = pictures(tmp, ref, 'movie', plugin, writer)
                observed = tuple(h[-1] for h, _ in reference)
                require(
                    len(observed) == 2 * len(times) and sorted(observed) == sorted(times * 2),
                    'duration set',
                )
                require((observed == times * 2) == correct, 'VFR result')
                ref_pixels = b''.join(data for _, data in reference)
                err = metrics(ref_pixels, cli * 2, b)[0]
                require(err == 0 or (plugin == 'openh264' and gop == 'b'), 'reconstruction status')
                status = 'same'
                try:
                    frames = pictures(tmp, rs, 'movie', plugin, writer)
                except RuntimeError as exc:
                    require((tmp / 'decoded').stat().st_size == 0, 'seek failed after sequential decode')
                    if not correct and 'decoder output order' in str(exc):
                        status = 'rejected-order'
                    elif err and 'UnverifiedReconstruction' in str(exc):
                        status = 'rejected-pixels'
                    else:
                        raise
                else:
                    require(correct and err == 0 and reference == frames, 'missing reconstruction guard')
                yield (
                    writer,
                    b,
                    gop,
                    clock,
                    plugin,
                    ' '.join(map(str, times)),
                    ' '.join(map(str, pts)),
                    ' '.join(map(str, observed[: len(times)])),
                    err,
                    status,
                    len(observed) * 2 if status == 'same' else 0,
                )


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--work', type=Path, default=ROOT / 'target/avc')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    os.environ.pop('AVC_COMPARE_RECONSTRUCTION', None)
    require(sys.byteorder == 'little', 'little-endian fixtures')
    work = args.work.resolve()
    tools = {'rust': work / 'avc-worker', 'libheif': work / 'avc-reference'}
    for tool in tools.values():
        print(invoke(work, tool), end='')
    upstream = ElementTree.parse(work / 'results/avc_box.xml').find('testsuite')
    require(
        upstream is not None and all(upstream.get(k) == '0' for k in ('skipped', 'errors', 'failures')),
        'avc_box',
    )
    cases = upstream.findall('testcase')
    save(
        work,
        'avc-upstream',
        'suite roots executions assertions',
        [('avc_box', len({c.get('name').split('/')[0] for c in cases}), len(cases), upstream.get('tests'))],
        args.check,
    )
    for name, run, columns in [
        ('lossless', still_checks, 'writer depth setting bytes max_abs psnr'),
        (
            'aperture',
            aperture,
            'writer width height depth mode decoder plane_bytes source_max_abs libheif_max_abs',
        ),
        ('lengths', prefixes, 'kind prefix decoder rust libheif'),
        ('switch', switch, 'middle depth decoder libheif_decoder frames seeks result'),
        (
            'reorder',
            reordered,
            'writer depth gop clock decoder durations packet_pts libheif_durations libheif_max_abs rust_status seeks',
        ),
    ]:
        with TemporaryDirectory(dir=work) as td:
            rows = list(run(Path(td), tools))
            save(work, 'avc-' + name, columns, rows, args.check)
            print(name, len(rows), flush=True)
    suite(work, tools, args.check)


if __name__ == '__main__':
    main()
