#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check edited playback against exact fractions and record both external players."""
import argparse
import csv
from fractions import Fraction as F
from itertools import accumulate, product
import io
from pathlib import Path
import re
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

from interop import ROOT, DURATIONS, frames, run, require

BASELINE = ROOT / 'docs/sequence-timeline.csv'
# Movie Hz, passes (including the last), final movie ticks, (length, media tick, rate).
# The actual media is always 1000 Hz with 9 variable-duration samples.
CASES = {
    'plain': (1000, 1, 0, []),
    'fraction': (600, 1, 0, [(37, 9, 1), (83, 100, 1)]),
    'gap': (300, 1, 0, [(1, -1, 1), (34, 15, 1), (2, -1, 1), (17, 200, 1)]),
    'half': (1000, 1, 0, [(250, 0, F(1, 2))]),
    'double': (1000, 1, 0, [(137, 0, 2)]),
    'dwell': (1000, 1, 0, [(57, 49, 0), (80, 180, 1)]),
    'ramp': (600, 1, 0, [(55, 7, F(3, 2)), (50, 156, F(3, 4)), (16, 277, 2)]),
    'tail': (1000, 3, 131, [(334, 0, 1)]),
    'tail-boundary': (1000, 2, 97, [(334, 0, 1)]),
    'tail-gap': (1000, 2, 99, [(97, 0, 1), (5, -1, 1), (150, 100, 1)]),
    'tail-empty': (1000, 2, 5, [(10, -1, 1), (200, 10, 1)]),
    'combined': (600, 3, 83, [(33, 53, 2), (7, -1, 1), (75, 91, F(3, 2)), (9, 301, 0)]),
}


def intervals(case):
    hz, passes, tail, edits = case
    edits = edits or [(sum(DURATIONS), 0, 1)]
    total = F(sum(d for d, _, _ in edits), hz)
    bounds = list(accumulate(DURATIONS, initial=0))
    for play in range(passes):
        base = play * total
        stop = base + (F(tail, hz) if play+1 == passes and tail else total)
        pts, index = base, 0
        for d, start, rate in edits:
            end = pts + F(d, hz)
            if start >= 0:
                for sample, (x, y) in enumerate(zip(bounds, bounds[1:])):
                    if rate == 0:
                        if not x <= start < y:
                            continue
                        lo, hi = pts, end
                    else:
                        lo = max(pts, pts + F(x-start, 1000)/rate)
                        hi = min(end, pts + F(y-start, 1000)/rate)
                    hi = min(hi, stop)
                    if lo < hi:
                        yield play, index, sample, lo, hi-lo
                        index += 1
            pts = end


def rust(work, fmt, path, threads, case, mixed, source):
    payload = run(work/'rust', 'timeline', fmt, path, threads).stdout
    raw = io.BytesIO(payload)
    clock, scale, duration, tail, descriptions = map(int, raw.readline().split())
    hz, _, final, cuts = case
    require((clock, descriptions) == (1000, 1+mixed), 'description count or media scale')
    require(F(duration, scale) == F(sum(c[0] for c in cuts) or 334, hz), 'pass duration')
    require(F(tail, scale) == F(final, hz), 'tail')
    for play, index, sample, pts, dt in intervals(case):
        p, i, n, time, length, depth = map(int, raw.readline().split())
        bits, pixels = source[sample]
        require((p, i, n, F(time, scale), F(length, scale), depth) ==
                (play, index, sample, pts, dt, bits), f'Rust timing at {play}/{index}')
        require(raw.read(len(pixels)) == pixels, f'Rust pixels at {play}/{index}')
    require(not raw.read(), 'extra frame')
    return scale, payload


def command(*args):
    return subprocess.run(list(map(str, args)), capture_output=True, timeout=45)


def libheif(work, fmt, path, edited, source):
    args = [work/'reference', 'read', fmt, path, 0, 0, 1]
    p = command(*args, *([1] if edited else []))
    if p.returncode:
        return None
    data = io.BytesIO(p.stdout)
    w, h, _, scale, _ = map(int, data.readline().split())
    require((w, h) == (64, 64) and scale > 0, 'reference clock or size')
    result = []
    while header := data.read(5):
        dt, bits = struct.unpack('<IB', header)
        frame = data.read(6144*(1+(bits > 8)))
        result.append((source.get((bits, frame), -1), None, F(dt, scale)))
    return result


def ffmpeg(path, edited, checksums, retries=3):
    opts = ['-ignore_editlist', int(not edited), '-i', path]
    # showinfo runs before any output conversion. Check native format and
    # the checksum of active rows, excluding stride padding on all planes.
    p = command('ffmpeg', '-nostdin', '-nostats', '-filter_threads', 1, '-v', 'info', '-xerror', '-copyts', '-threads', 1, *opts, '-map', '0:v:0',
                '-vf', 'showinfo', '-threads:v', 1, '-fps_mode', 'passthrough', '-f', 'null', '-')
    if p.returncode:
        return None
    log = p.stderr.decode(errors='replace')
    images = re.findall(r'pts:\s*(-?\d+).*?duration:\s*(\d+).*?fmt:(\w+) .*?checksum:([0-9A-F]{8})', log)
    # FFmpeg writes each showinfo line in fragments. Other log messages can
    # interleave on stderr. Retry only an unreadable log, never a difference.
    if len(images) != log.count('plane_checksum:'):
        require(retries, 'unrecognized showinfo record')
        return ffmpeg(path, edited, checksums, retries-1)
    clocks = set(re.findall(r'config in time_base: (\d+/\d+)', log))
    require(not images or len(clocks) == 1, 'unexpected FFmpeg clock')
    clock = F(clocks.pop()) if images else F(1)
    return [(checksums.get((fmt.replace('yuvj420p', 'yuv420p'), int(digest, 16)), -1),
             int(pts)*clock, int(dt)*clock) for pts, dt, fmt, digest in images]


def compare(actual, expected):
    if actual is None:
        return 'error', ''
    if [n for n, _, _ in actual] != [n for n, _, _ in expected]:
        return 'pixels' if any(n < 0 for n, _, _ in actual) else 'order/count', len(actual)
    if any(dt != d or (pts is not None and pts != t)
           for (_, pts, dt), (_, t, d) in zip(actual, expected)):
        return 'timing', len(actual)
    # libheif exposes frame durations only. Gaps cannot be reconstructed.
    if actual and actual[0][1] is None and any(
            t != sum(d for _, _, d in expected[:i]) for i, (_, t, _) in enumerate(expected)):
        return 'gap-unreported', len(actual)
    return 'exact', len(actual)


def check(work, folder, fmt, bits, mixed):
    files, intra = [], []
    source = []
    for depth in (bits, 10 if bits != 10 else 8):
        path = folder/f'input-{depth}.{fmt}'
        files.append(path)
        data = frames(depth, 0)
        run(work/'rust', 'write', fmt, path, depth, 0, 3, 1, -1, data=data)
        intra.append(folder/f'intra-{depth}.{fmt}')
        run(work/'rust', 'write', fmt, intra[-1], depth, 0, 1, 1, -1, data=data)
        size = len(data)//9
        source.append([(depth, data[i+4:i+size]) for i in range(0, len(data), size)])
    samples = [source[int(mixed and 3 <= i < 6)][i] for i in range(9)]
    by_content = {v: i for i, v in enumerate(samples)}
    by_sum = {('yuv420p' if d == 8 else f'yuv420p{d}le', zlib.adler32(b, 0)): i
              for (d, b), i in by_content.items()}
    require(len(by_sum) == 9, 'unique source checksums')
    for name, case in CASES.items():
        hz, passes, tail, cuts = case
        path = folder/f'{name}.{fmt}'
        plan = [hz, passes, tail] + [v for d, t, rate in cuts for v in (d, t, int(rate*65536))]
        run(work/'rust', 'remux', fmt, path, *files, int(mixed), data=' '.join(map(str, plan)).encode())
        one = rust(work, fmt, path, 1, case, mixed, samples)
        require(one == rust(work, fmt, path, 4, case, mixed, samples), 'thread difference')
        expected = [(n, t, dt) for _, _, n, t, dt in intervals(case)]
        row = [fmt, bits, int(mixed), name, hz, one[0], passes, tail, len(expected),
               len(expected)*6, 'exact']
        for edited in (False, True):
            target = expected if edited else [(n, t, dt) for _, _, n, t, dt in intervals(CASES['plain'])]
            for actual in (libheif(work, fmt, path, edited, by_content), ffmpeg(path, edited, by_sum)):
                row.extend(compare(actual, target))
        if cuts and all(t >= 0 for _, t, _ in cuts):
            run(work/'rust', 'flatten', fmt, path, *intra, int(mixed))
            flat = Path(str(path)+'.flat')
            for actual in (libheif(work, fmt, flat, True, by_content), ffmpeg(flat, True, by_sum)):
                row.extend(compare(actual, expected))
        else:
            row.extend(['']*4)
        require(row[11:15] == ['exact', 9, 'exact', 9], 'original media mismatch')
        if row[19]:
            require(row[19:] == ['exact', len(expected)]*2, 'flattened timeline mismatch')
        print(*row, flush=True)
        yield row


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow('codec,bits,switch,case,movie_hz,presentation_hz,passes,tail_movie_ticks,'
                   'frames,rust_seeks,rust,libheif_raw,libheif_raw_frames,ffmpeg_raw,ffmpeg_raw_frames,'
                   'libheif_edit,libheif_edit_frames,ffmpeg_edit,ffmpeg_edit_frames,'
                   'libheif_flat,libheif_flat_frames,ffmpeg_flat,ffmpeg_flat_frames'.split(','))
    with TemporaryDirectory(dir=args.work) as tmp:
        for fmt, bits, mixed in product(('heic', 'avif'), (8, 10, 12), (False, True)):
            table.writerows(check(args.work, Path(tmp), fmt, bits, mixed))
    data = output.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'timeline report changed')
    (args.work / BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
