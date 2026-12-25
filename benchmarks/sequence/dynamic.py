#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare physical packets, decoded pictures and playback clocks independently."""
import argparse
import csv
from fractions import Fraction as Q
import hashlib
import io
import json
import re
import zlib
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from interop import ROOT, require, run

BASELINE = ROOT/'docs/sequence-dynamic.csv'
DT = (40, 20, 30)*3
LAYOUTS = ('base', 'size', 'codec', 'both')


def source(work, root, codec, bits, w):
    path = root/f'{w}-{bits}.{codec}'
    packets = []
    data = bytearray()
    n = w*64*3//2
    for i, dt in enumerate(DT):
        values = [(j*5 + 41*(j//w) + i*(3 + j%9) + w) % (1 << bits) for j in range(n)]
        body = struct.pack(f'<{n}'+('B' if bits == 8 else 'H'), *values)
        packets.append(body)
        data.extend(struct.pack('<I', dt)+body)
    run(work/'rust', 'write' if w == 64 else 'wide-source', codec, path, bits, 0, 3, 1, -1, data=data)
    raw = raw_packets(work, path)
    require(len(raw) == 9 and [d for d, _ in raw] == list(DT), 'source unavailable')
    expected = [(dt, (w, 64, bits, body)) for dt, body in zip(DT, packets)]
    require(reference(work, path, False) == expected, 'libheif source decode')
    pixel, pts = ffmpeg(path, False)
    require(pixel == [digest(b) for b in packets] and pts == starts(DT), 'FFmpeg source decode')
    return path, packets, raw


def digest(b):
    return hashlib.sha256(b).hexdigest()


def starts(lengths):
    result = []
    t = 0
    for n in lengths:
        result.append(t)
        t += n
    return result


def external(binary, *args):
    try:
        p = subprocess.run([str(binary), *map(str, args)], capture_output=True, timeout=20)
    except subprocess.TimeoutExpired as e:
        raise ValueError(f'{binary} timed out') from e
    require(p.returncode >= 0, f'{binary} exited on signal {p.returncode}')
    return p


def raw_packets(work, path):
    p = external(work/'reference', 'tracks-read', 'heic', path, 0)
    if p.returncode:
        return []
    r = io.BytesIO(p.stdout)
    r.readline()
    require(r.readline().startswith(b't 1 '), 'unexpected track')
    packets = []
    while line := r.readline():
        tag, track, dt, size = line.split()
        require((tag, track) == (b's', b'1'), 'unexpected record')
        packets.append((int(dt), r.read(int(size))))
    return packets


def reference(work, path, edits):
    p = external(work/'reference', 'dynamic', 'heic', path, 0, int(edits), 1)
    if p.returncode:
        return []
    r = io.BytesIO(p.stdout)
    require(int(r.readline().split()[3]) == 1000, "reference timescale")
    result = []
    while header := r.read(9):
        dt, bits, w, h = struct.unpack('<IBHH', header)
        body = r.read(w*h*3//2*(1 if bits == 8 else 2))
        result.append((dt, (w, h, bits, body)))
    return result


def ffmpeg(path, edits):
    p = external('ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-threads', 1,
                 '-ignore_editlist', int(not edits), '-i', path, '-map', '0:v:0',
                 '-fps_mode', 'passthrough', '-noautoscale', '-threads:v', 1,
                 '-enc_time_base', '1:1000', '-f', 'framehash', '-hash', 'sha256', '-')
    if p.returncode:
        return [], []
    rows = [line.split(',') for line in p.stdout.decode().splitlines() if line and line[0] != '#']
    return [a[-1].strip() for a in rows], [int(a[2]) for a in rows]


def playback(path, retries=3):
    # Read timestamps and native-plane checksums before any output scaling.
    p = external('ffmpeg', '-nostdin', '-nostats', '-filter_threads', 1, '-v', 'info',
                 '-xerror', '-copyts', '-threads', 1, '-i', path, '-map', '0:v:0',
                 '-vf', 'showinfo', '-threads:v', 1, '-fps_mode', 'passthrough', '-f', 'null', '-')
    log = p.stderr.decode(errors='replace')
    warning = 'multiple-fourcc' if 'multiple fourcc not supported' in log else ''
    if p.returncode:
        return [], [], [], warning
    images = re.findall(r'pts:\s*(-?\d+).*?duration:\s*(\d+).*?fmt:(\w+) .*?s:(\d+)x(\d+) .*?checksum:([0-9A-F]{8})', log)
    if len(images) != log.count('plane_checksum:'):
        require(retries, 'unrecognized showinfo record')
        return playback(path, retries-1)
    clocks = set(re.findall(r'config in time_base: (\d+/\d+)', log))
    require(not images or clocks == {'1/1000'}, f'FFmpeg clocks {clocks}')
    pics = [(int(w), int(h), fmt.replace('yuvj420p', 'yuv420p'), int(checksum, 16))
            for _, _, fmt, w, h, checksum in images]
    return pics, [int(row[0]) for row in images], [int(row[1]) for row in images], warning


def probe(path, packets, times):
    p = external('ffprobe', '-v', 'error', '-ignore_editlist', 1, '-show_packets',
                 '-show_entries', 'packet=pts,dts,duration,size,data_hash', '-show_data_hash',
                 'sha256', '-of', 'json', path)
    require(not p.returncode, 'ffprobe failed')
    data = json.loads(p.stdout).get('packets', [])
    expected = [(str(len(b)), 'SHA256:'+digest(b)) for _, b in packets]
    actual = [(x['size'], x['data_hash']) for x in data]
    require(len(actual) in (6, 9), 'unexpected FFmpeg packet count')
    ids = list(range(9)) if len(actual) == 9 else [0, 1, 2, 6, 7, 8]
    require(actual == [expected[i] for i in ids], 'unexpected FFmpeg packet bytes')
    delta = {a['dts']-times[i][0] for a, i in zip(data, ids)}
    pts = [a['pts'] for a in data] == [times[i][1] for i in ids]
    durations = [a.get('duration') for a in data]
    timing = ('missing' if all(v is None for v in durations) else
              'exact' if durations == [times[i][2] for i in ids] else 'different')
    return len(ids), delta.pop() if len(delta) == 1 else 'variable', 'exact' if pts else 'different', timing


def presentation(mode, order):
    # Intersect the source frame intervals with the requested media range.
    # In reverse, media_time is the instant just beyond the first visible tick.
    if mode == 'split':
        edits = [(80, 260, -2), (10, None, 1), (95, 20, 1), (130, 150, Q(-1, 2))]
    elif mode == 'reverse':
        edits = [(270, 270, -1)]
    elif mode == 'reverse-ctts':
        edits = [(180, 270, Q(-3, 2))]
    else:
        edits = [(270, 0, 1)]
    frames = []
    clock = 0
    for length, start, rate in edits:
        if start is not None:
            for i, pos in enumerate(starts(DT)):
                lo, hi = sorted((Q(pos-start)/rate, Q(pos+DT[i]-start)/rate))
                lo, hi = max(0, lo), min(length, hi)
                if hi > lo:
                    frames.append((clock+lo, hi-lo, order.index(i)))
        clock += length
    if mode == 'split':
        frames += [(clock+t, min(55-t, n), i) for t, n, i in frames if t < 55]
    return sorted(frames)


def check(work, root, sources, codec, bits, layout, mode):
    other = ('avif' if codec == 'heic' else 'heic') if layout in ('codec', 'both') else codec
    width = 96 if layout in ('size', 'both') else 64
    a, b = sources[codec, bits, 64], sources[other, bits, width]
    path = root/'test.heif'
    result = run(work/'rust', 'dynamic', path, a[0], b[0], mode, layout)
    stream = io.BytesIO(result.stdout)
    pictures, packets, order, sizes = [], [], [], []
    for i in range(9):
        mid = 3 <= i < 6
        src = b if mid else a
        packets.append(src[2][i])
        pictures.append(src[1][i])
        sizes.append(width if mid else 64)
        swap = 'ctts' in mode and (other if mid else codec) == 'avif'
        order.append(3*(i//3)+[0, 2, 1][i % 3] if swap else i)
    times = []
    dts = starts(DT)
    shift = max(dts[i]-dts[k] for i, k in enumerate(order)) if mode == 'ctts0' else 0
    for i, k in enumerate(order):
        desc = 2 if layout != 'base' and 3 <= i < 6 else 1
        expected = [desc, sizes[i], 64, dts[i], DT[i], dts[k]+shift, dts[k], DT[k]]
        line = stream.readline().split()
        require(line[0] == b's' and list(map(int, line[1:])) == expected, 'raw sample timing')
        times.append((dts[i], dts[k]+shift, DT[i]))
    frames = presentation(mode, order)
    for pts, dt, i in frames:
        tag, *header = stream.readline().split()
        j, t, n, hz, w, h, depth, size = map(int, header)
        require(tag == b'f' and (j, Q(t*1000, hz), Q(n*1000, hz)) == (i, pts, dt), 'Rust timing')
        require((w, h, depth) == (sizes[i], 64, bits) and stream.read(size) == pictures[i],
                'Rust frame data')
    require(not stream.read(), 'extra frames')
    lib_raw = raw_packets(work, path)
    ff_raw = probe(path, packets, times)
    ref = reference(work, path, True)
    ff, ffpts, ffdt, warning = playback(path)
    bodies = [(sizes[i], 64, bits, pictures[i]) for _, _, i in frames]
    checksum = [(w, h, 'yuv420p' if bit == 8 else f'yuv420p{bit}le', zlib.adler32(buf, 0))
                for w, h, bit, buf in bodies]
    require(lib_raw == packets, 'libheif raw sample bytes or durations')

    def verdict(got, expected):
        return 'exact' if got == expected else 'different' if got else 'unavailable'

    return [codec, other, bits, layout, mode, shift, len(frames), len(frames)*6,
            len(frames)*4 if layout in ('base', 'size') else 0, 'exact',
            verdict(lib_raw, packets), *ff_raw,
            len(ref), verdict([p for _, p in ref], bodies), verdict([n for n, _ in ref], [n for _, n, _ in frames]),
            len(ff), verdict(ff, checksum), verdict(ffpts, [t for t, _, _ in frames]),
            verdict(ffdt, [dt for _, dt, _ in frames]), warning]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow(('first middle bits layout mode ctts_shift frames mixed_seeks native_seeks rust '
                    'libheif_packets ffmpeg_packets ffmpeg_dts_delta ffmpeg_packet_pts ffmpeg_packet_duration libheif_frames libheif_pixels '
                    'libheif_duration ffmpeg_frames ffmpeg_pixels ffmpeg_pts ffmpeg_duration ffmpeg_warning').split())
    with TemporaryDirectory(dir=args.work) as tmp:
        root = Path(tmp)
        for bits in (8, 10, 12):
            sources = {(c, bits, w): source(args.work, root, c, bits, w)
                       for c in ('avif', 'heic') for w in (64, 96)}
            for codec in ('avif', 'heic'):
                for layout in LAYOUTS:
                    modes = ['normal', 'reverse', 'split']
                    if codec == 'avif' or layout in ('codec', 'both'):
                        modes.extend(['ctts0', 'ctts1', 'reverse-ctts'])
                    for mode in modes:
                        print(codec, bits, layout, mode, flush=True)
                        table.writerow(check(args.work, root, sources, codec, bits, layout, mode))
    data = buf.getvalue().encode()
    (args.work/BASELINE.name).write_bytes(data)
    if args.check:
        require(BASELINE.read_bytes() == data, 'dynamic comparison changed')


if __name__ == '__main__':
    main()
