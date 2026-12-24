#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read independent primary items, HEVC B pictures and signed sample offsets."""
import argparse
import csv
import io
from itertools import accumulate, product
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

from interop import DURATIONS, ROOT, frames, require, run

BASELINE = ROOT / 'docs/sequence-composition.csv'
HEADER = ('codec', 'writer', 'depth', 'alpha', 'quality', 'interval', 'max_b', 'clock', 'plays',
          'cover_bits', 'cover', 'frames', 'stts', 'ctts_v1', 'b_pictures', 'ffmpeg',
          'reference', 'rust', 'rust_seeks', 'replayed_frames')


def scenarios():
    # Each profile is written independently by both implementations.
    for codec in ('heic', 'avif'):
        yield codec, 1, 0, 'vfr', -1, 1, True
        yield codec, 3, 0, 'vfr', 75, 2, True
    yield 'heic', 6, 1, 'cfr', -1, 1, False
    yield 'heic', 12, 2, 'cfr', -1, 1, True
    yield 'heic', 12, 3, 'cfr', -1, 1, True
    yield 'heic', 12, 2, 'vfr', -1, 1, True


def cover(depth):
    if not depth:
        return b''
    mask = (1 << depth) - 1
    samples = [(i * 13 + 45 + (i // 128) * 23) & mask for i in range(128 * 64 * 3 // 2)]
    return struct.pack('<12288' + ('B' if depth == 8 else 'H'), *samples)


def boxes(data, name):
    """Small, independent table reader for these locally generated files only."""
    pos = 0
    while pos < len(data):
        size, kind = struct.unpack_from('>I4s', data, pos)
        require(8 <= size <= len(data) - pos, 'box bounds')
        if kind == name:
            yield data[pos + 8:pos + size]
        pos += size


def timings(file, alpha, samples=len(DURATIONS)):
    movie, = boxes(file.read_bytes(), b'moov')
    tracks = list(boxes(movie, b'trak'))
    require(len(tracks) == 1 + alpha, 'track count')
    for track in tracks:
        for kind in (b'mdia', b'minf', b'stbl'):
            track, = boxes(track, kind)

        def table(kind, version):
            payload, = boxes(track, kind)
            flags, count = struct.unpack_from('>II', payload)
            require(flags == version << 24 and len(payload) == 8 + 8 * count, 'table header')
            values = []
            for n, v in struct.iter_unpack('>Ii' if version else '>II', payload[8:]):
                require(0 < n <= samples - len(values), 'run length')
                values.extend([v] * n)
            require(len(values) == samples, 'sample count')
            return tuple(values)

        steps = table(b'stts', 0)
        offsets = table(b'ctts', 1) if list(boxes(track, b'ctts')) else ()
        yield steps, offsets


def unpack(raw, depth, alpha, samples):
    size = (6144 + 4096 * alpha) * (1 if depth == 8 else 2)
    require(len(raw) == (size + 4) * samples, 'decoded length')
    times, pictures = [], []
    for pos in range(0, len(raw), size + 4):
        times.append(struct.unpack_from('<I', raw, pos)[0])
        pictures.append(raw[pos + 4:pos + 4 + size])
    return tuple(times), pictures


def ffmpeg(file, alpha, depth, pts, pictures, offsets):
    """Independently decode the hvc1 picture and optional auxv, skipping the pitm."""
    probe = run(Path('ffprobe'), '-v', 'error', '-show_streams', '-show_frames',
                '-show_entries', 'stream=index,width,time_base:frame=stream_index,pts,pict_type',
                '-of', 'json', file)
    report = json.loads(probe.stdout)
    streams = [s for s in report['streams'] if s['width'] == 64]
    require(len(streams) == 1 + alpha, 'FFmpeg stream count')
    length = 6144 * (1 if depth == 8 else 2)
    counts = []
    for i, stream in enumerate(streams):
        index = stream['index']
        require(stream['time_base'] == '1/1000', 'FFmpeg media clock')
        rows = [x for x in report['frames'] if x['stream_index'] == index]
        require([x['pts'] for x in rows] == pts, 'FFmpeg PTS')
        counts.append(sum(x['pict_type'] == 'B' for x in rows))
        require(counts[-1] > 0, 'stream has no B pictures')
        data = run(Path('ffmpeg'), '-v', 'error', '-xerror', '-threads', 1, '-i', file,
                   '-map', f'0:{index}', '-fps_mode', 'passthrough', '-f', 'rawvideo', '-')
        expected = b''.join(x[length:] if i else x[:length] for x in pictures)
        require(data.stdout == expected, 'FFmpeg native pixels')
        require(any(v < 0 for v in offsets[i]) and any(v > 0 for v in offsets[i]),
                'expected both signs in ctts')
    return counts[0]


def check(work, file, writer, depth, alpha, codec, interval, b, clock, quality, plays, has_cover,
          *, sweep=False):
    if sweep:
        # Two complete GOPs, then one short group to drain. At interval=b+2
        # each full group has just enough space for two references.
        duration = tuple(DURATIONS[i % len(DURATIONS)] for i in range(2 * interval + 3))
    else:
        duration = DURATIONS if clock == 'vfr' else (40,) * len(DURATIONS)
    pts = list(accumulate(duration, initial=0))[:-1]
    source = frames(depth, alpha, duration)
    poster_depth = {8: 10, 10: 12, 12: 8}[depth] if has_cover else 0
    poster = cover(poster_depth)
    args = (codec, file, depth, alpha)
    run(work / writer, 'write', *args, interval, plays, quality, b, poster_depth, data=poster + source)
    if poster:
        for name in ('rust', 'reference'):
            result = run(work / name, 'cover', codec, file, poster_depth)
            require(result.stdout == poster, f'{name} primary pixels')
    tables = list(timings(file, alpha, len(pts)))
    steps, offsets = tables[0]
    for dt, ctts in tables:
        require(bool(ctts) == bool(b), 'unexpected ctts presence')
        require(sum(dt) == sum(duration), 'media length')
        if not b:
            require(dt == duration, 'no reorder stts')
    # libheif 1.23.7 multiplies the physical/display index difference by
    # the last input duration in this delayed x265 case. Two pictures get
    # the same CTS. Do not reinterpret malformed timing as a successful read.
    conflict = writer == 'reference' and b and clock == 'vfr'
    for track, (dt, ctts) in enumerate(tables):
        times = [dts + v for dts, v in zip(accumulate(dt, initial=0), ctts)]
        if conflict:
            # libheif opens a separate Alpha encoder with its own GOP.
            if track == 0:
                require(times == [0, 122, 82, 122, 262, 170, 201, 314, 273],
                        'unexpected upstream picture CTS')
            order = [i + v // duration[-1] for i, v in enumerate(ctts)]
            require(all(v % duration[-1] == 0 for v in ctts) and
                    sorted(order) == list(range(len(duration))) and
                    dt == tuple(duration[i] for i in order), 'unexpected upstream time mapping')
        elif b:
            require(sorted(times) == pts and dt == duration, 'invalid stts/ctts timeline')
    header = f'64 64 1000 1000 {plays}\n'.encode()
    expected = None
    for threads, name in product((1, 4), ('reference', 'rust')):
        if conflict and name == 'rust':
            r = subprocess.run([work / name, 'read', *map(str, (*args, threads))],
                               capture_output=True, timeout=180)
            require(r.returncode == 1 and not r.stdout and
                    b'duplicate or out-of-range composition time' in r.stderr,
                    'expected rejection of duplicate CTS')
            continue
        result = run(work / name, 'read', *args, threads)
        if name == 'rust' and writer == 'rust':
            sync = json.loads(result.stderr.decode().splitlines()[-1])
            require(sync == list(range(0, len(pts), interval)), 'sync samples')
        out = result.stdout
        require(out.startswith(header), 'dimensions, timescales or loop count')
        raw = out[len(header):]
        dt, pics = unpack(raw, depth, alpha, len(pts))
        require(dt == (steps if conflict else duration), f'{name} durations')
        require(expected is None or raw == expected, 'readers disagree')
        if quality == -1:
            require(pics == unpack(source, depth, alpha, len(pts))[1], 'lossless source mismatch')
        expected = raw
    if plays > 1:
        for name in ('rust', 'reference'):
            out = run(work / name, 'read', *args, 1, len(pts) * plays).stdout
            require(out == header + expected * plays, 'loop differs')
    count = 0
    if b and not conflict:
        count = ffmpeg(file, alpha, depth, pts, unpack(expected, depth, alpha, len(pts))[1],
                       [table[1] for table in tables])
        if sweep:
            require(count == 2 * b + 1, 'B picture count across two GOPs and the short tail')
    return [codec, writer, depth, alpha, 'lossless' if quality == -1 else quality,
            interval, b, clock, plays, poster_depth or '', 'exact' if has_cover else 'n/a',
            len(pts), ' '.join(map(str, steps)), ' '.join(map(str, offsets)),
            count if not conflict else '', 'exact' if count else 'n/a',
            'wrong-duration' if conflict else 'exact', 'duplicate-cts' if conflict else 'exact',
            0 if conflict else 4 * len(pts), 0 if plays == 1 else plays * len(pts)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--output', type=Path)
    ap.add_argument('--check', action='store_true')
    ap.add_argument('--sweep', action='store_true',
                    help='test every HEVC B-frame limit across keyframes instead of the main suite')
    args = ap.parse_args()
    require(sys.byteorder == 'little', 'little-endian reference worker required')
    report = io.StringIO()
    writer = csv.writer(report, lineterminator='\n')
    writer.writerow(HEADER)
    if args.sweep:
        baseline = BASELINE.with_name('sequence-gops.csv')
        cases = [(d, a, ('heic', b + 2, b, 'vfr', -1, 1, True), 'rust')
                 for b in range(1, 17) for d, a in ((8, 0), (10, 1), (12, 1))]
    else:
        baseline = BASELINE
        cases = list(product((8, 10, 12), (0, 1), scenarios(), ('rust', 'reference')))
    failures = 0
    with TemporaryDirectory(dir=args.work) as tmp:
        for i, (depth, alpha, profile, name) in enumerate(cases):
            try:
                file = Path(tmp) / f'{i}.{profile[0]}'
                writer.writerow(check(args.work, file, name, depth, alpha, *profile, sweep=args.sweep))
            except (ValueError, subprocess.TimeoutExpired) as e:
                failures += 1
                print(name, depth, alpha, profile, str(e)[-450:], file=sys.stderr, flush=True)
            if i % 16 == 15:
                print(i + 1, 'files checked', flush=True)
    require(not failures, f'{failures} unexpected differences')
    data = report.getvalue().encode()
    if args.check:
        require(data == baseline.read_bytes(), f'{baseline.name} changed')
    (args.output or args.work / baseline.name).write_bytes(data)


if __name__ == '__main__':
    main()
