#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check HEVC prediction, signed/unsigned offsets, native pixels and actual drain behaviour."""
import argparse
import csv
from hashlib import sha256
import io
from itertools import accumulate, product
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

from composition import boxes, cover
from interop import DURATIONS, ROOT, frames, require, run

BASELINE = ROOT / 'docs/sequence-open-gop.csv'
LIMITS = ROOT / 'docs/sequence-pyramid-limits.csv'
HEADER = ('source', 'writer', 'depth', 'alpha', 'open_gop', 'b_pyramid', 'ctts', 'clock',
          'frames', 'interval', 'sync_decode_order', 'cra', 'rasl', 'b_pictures', 'reference_b',
          'shift', 'alpha_shift', 'duration', 'timescale', 'cover', 'rust', 'rust_seeks', 'ffmpeg',
          'libheif', 'libheif_frames', 'missing_indices', 'alpha_mismatches', 'duration_mismatches',
          'libheif_repetitions')


def one(data, kind):
    payload, = boxes(data, kind)
    return payload


def timing(track, version, duration):
    """Check the raw table and edit, independent of either library's interpretation."""
    table = track
    for kind in (b'mdia', b'minf', b'stbl'):
        table = one(table, kind)

    def values(kind, flags):
        data = one(table, kind)
        v, count = struct.unpack_from('>II', data)
        require(v == flags << 24 and len(data) == 8 + count * 8, 'timing header')
        result = []
        for n, x in struct.iter_unpack('>Ii' if flags else '>II', data[8:]):
            require(0 < n <= len(duration) - len(result), 'timing run')
            result.extend([x] * n)
        require(len(result) == len(duration), 'timing length')
        return result

    dt = values(b'stts', 0)
    offsets = values(b'ctts', version)
    require(dt == duration, 'decode slots')
    if version == 0:
        flags, count, length, shift, rate = struct.unpack('>IIIiI', one(one(track, b'edts'), b'elst'))
        require((flags, count, length, rate) == (0, 1, sum(dt), 65536), 'unsigned timing edit')
        require(shift > 0 and min(offsets) == 0, 'minimal unsigned shift')
    else:
        require(not list(boxes(track, b'edts')), 'unexpected edit')
        require(min(offsets) < 0 < max(offsets), 'signed composition offsets')
        shift = 0
    pts = list(accumulate(dt, initial=0))[:-1]
    times = [dts + x - shift for dts, x in zip(pts, offsets)]
    require(sorted(times) == pts, 'normalized PTS')
    sync = one(table, b'stss')
    flags, count = struct.unpack_from('>II', sync)
    indices = [i - 1 for i, in struct.iter_unpack('>I', sync[8:])]
    require(flags == 0 and len(indices) == count, 'sync table')
    return shift, times, indices


def nal_type(sample):
    """Find the first VCL NAL in an hvc1 sample using four-byte lengths."""
    while sample:
        n, = struct.unpack_from('>I', sample)
        require(2 <= n <= len(sample) - 4, 'NAL length')
        kind = sample[4] >> 1
        if kind < 32:
            return kind
        sample = sample[4+n:]
    raise ValueError('no coded picture')


def inspect(file, depth, alpha, width, height, scale, duration, expected, version, interval,
            opened, pyramid, writer):
    data = file.read_bytes()
    tracks = list(boxes(one(data, b'moov'), b'trak'))
    pts = list(accumulate(duration, initial=0))[:-1]
    report = json.loads(run(Path('ffprobe'), '-v', 'error', '-show_streams', '-show_frames',
                            '-show_entries', 'stream=index,width,time_base:frame=stream_index,pts,'
                            'pkt_pos,pkt_size,pict_type', '-of', 'json', file).stdout)
    streams = [s for s in report['streams'] if s['width'] == width]
    require(len(tracks) == len(streams) == 1 + alpha, 'track count')
    shifts = []
    stats = None
    for i, (track, stream) in enumerate(zip(tracks, streams)):
        shift, times, indices = timing(track, version, duration)
        shifts.append(shift)
        index = stream['index']
        require(stream['time_base'] == f'1/{scale}', 'FFmpeg clock')
        rows = [x for x in report['frames'] if x['stream_index'] == index]
        require([x['pts'] for x in rows] == pts, 'FFmpeg display order')
        # pkt_pos links the decoded picture type to its VCL NAL, including
        # reference B pictures. Both writers store each track in decode order.
        ordered = sorted(rows, key=lambda r: int(r['pkt_pos']))
        require([x['pts'] for x in ordered] == times, 'packet vs composition order')
        kinds = []
        for row in ordered:
            pos, n = int(row['pkt_pos']), int(row['pkt_size'])
            kinds.append(nal_type(data[pos:pos+n]))
        require(indices == [j for j, k in enumerate(kinds) if 16 <= k <= 21], 'IRAP sync')
        if i == 0 or writer == 'rust':
            require([times[j] for j in indices] == pts[::interval], 'sync display time')
            cra = kinds.count(21)
            rasl = sum(k in (8, 9) for k in kinds)
            b = [k for k, r in zip(kinds, ordered) if r['pict_type'] == 'B']
            refs = sum(k in (1, 3, 5, 7, 9) for k in b)
            require(kinds[0] in (19, 20), 'initial IDR')
            require(cra == (len(indices)-1 if opened else 0) and bool(rasl) == bool(opened),
                    'CRA/RASL structure')
            require(0 <= refs < len(b) and bool(refs) == bool(pyramid), 'reference B pictures')
            if i == 0:
                stats = [' '.join(map(str, indices)), cra, rasl, len(b), refs]
        pixels = run(Path('ffmpeg'), '-v', 'error', '-xerror', '-threads', 1, '-i', file,
                     '-map', f'0:{index}', '-fps_mode', 'passthrough', '-f', 'rawvideo', '-').stdout
        split = width * height * 3 // 2 * (1 if depth == 8 else 2)
        require(pixels == b''.join(x[split:] if i else x[:split] for x in expected),
                'FFmpeg native pixels')
    return stats + [shifts[0], shifts[1] if alpha else '']


def read(binary, file, depth, alpha, threads, width, height, scale, repetitions, apply=False):
    cmd = [binary, 'read', 'heic', file, str(depth), str(alpha), str(threads)]
    if apply:
        cmd.append('1')  # libheif worker applies the edit list and reads up to EOS
    r = subprocess.run(cmd, capture_output=True, timeout=240)
    if r.returncode:
        require(apply and r.returncode == 1 and b'Did not decode all frames' in r.stderr,
                f'{binary.name}: {r.stderr[-300:]}')
    header, _, raw = r.stdout.partition(b'\n')
    require(header == f'{width} {height} {scale} {scale} {repetitions}'.encode(),
            f'{binary.name} header {header!r}')
    size = 4 + width * height * (3 + 2 * alpha) // 2 * (1 if depth == 8 else 2)
    require(len(raw) % size == 0, 'partial decoded frame')
    dt = [struct.unpack_from('<I', raw, i)[0] for i in range(0, len(raw), size)]
    pixels = [raw[i+4:i+size] for i in range(0, len(raw), size)]
    return dt, pixels, r.returncode


def check(args, root, source, writer, depth, alpha, opened, pyramid, version):
    work = args.work
    file = root / 'clip.heic'
    poster = cover(8)
    public = source != 'synthetic'
    if public:
        with (ROOT / 'docs/heic-sequence.csv').open() as f:
            records = list(csv.DictReader(f))
        width, height, scale = (int(records[0][k]) for k in ('width', 'height', 'timescale'))
        duration = [int(row['duration']) for row in records]
        interval = 12
        run(work / writer, 'transcode', 'heic', args.heic_data / 'heic.fyi' / source, file,
            3, opened, pyramid, version, data=poster)
    else:
        width, height, scale, interval = 64, 64, 1000, 8
        # libheif 1.23.7 emits conflicting timestamps for the P10.9 VFR
        # fixture. Keep the reverse direction on the valid constant-rate case.
        duration = [DURATIONS[i % len(DURATIONS)] if writer == 'rust' else 40 for i in range(17)]
        raw = frames(depth, alpha, duration)
        size = len(raw) // len(duration)
        original = [raw[i+4:i+size] for i in range(0, len(raw), size)]
        mode = [opened, pyramid] + ([version] if writer == 'rust' else [])
        run(work / writer, 'write', 'heic', file, depth, alpha, interval, 1, -1, 3, 8,
            *mode, data=poster + raw)
    for name in ('rust', 'reference'):
        require(run(work / name, 'cover', 'heic', file, 8).stdout == poster, 'cover')
    expected, reference = None, None
    split = width * height * 3 // 2 * (1 if depth == 8 else 2)
    # A nonzero edit media_time makes libheif report 0 (unrecognized
    # repeat pattern). Its API prescribes a single playback for that value.
    repetitions = int(version != 0)
    for threads in (1, 4):
        params = (file, depth, alpha, threads, width, height, scale)
        dt, pictures, _ = read(work / 'rust', *params, 1)
        require(dt == duration, 'Rust timing')
        if public:
            require([sha256(pic).hexdigest() for pic in pictures] ==
                    [row['yuv_sha256'] for row in records], 'public source')
        else:
            require(pictures == original, 'synthetic source')
        expected = pictures
        dt, decoded, error = read(work / 'reference', *params, repetitions, True)
        # Do not mask skipped pictures with an index-wise comparison.
        lookup = {pic[:split]: i for i, pic in enumerate(expected)}
        require(len(lookup) == len(duration), 'ambiguous source picture')
        ids = [lookup.get(pic[:split], -1) for pic in decoded]
        require(ids == sorted(set(ids)) and -1 not in ids, 'unexpected libheif pixels or order')
        missing = sorted(set(range(len(expected))) - set(ids))
        masks = sum(pic[split:] != expected[i][split:] for pic, i in zip(decoded, ids))
        wrong_dt = sum(t != duration[i] for t, i in zip(dt, ids))
        require(bool(missing) == bool(error), 'drain status')
        if not pyramid:
            require(not missing and not masks and not wrong_dt, 'flat B mismatch')
        require(error or (not masks and not wrong_dt), 'full-length libheif mismatch')
        result = ['short' if error else 'exact', len(ids), ' '.join(map(str, missing)), masks, wrong_dt]
        require(reference is None or reference == result, 'thread-dependent output')
        reference = result
        if args.diagnostic_reader:
            require(read(args.diagnostic_reader, *params, repetitions, True) ==
                    (duration, expected, 0), 'diagnostic reader')
    stats = inspect(file, depth, alpha, width, height, scale, duration, expected, version,
                    interval, opened, pyramid, writer)
    return [source, writer, depth, alpha, opened, pyramid, version,
            'vfr' if len(set(duration)) > 1 else 'cfr', len(duration), interval,
            *stats, sum(duration), scale, 'exact', 'exact', 4 * len(duration), 'exact',
            *reference, repetitions]


def check_loops(work, root):
    """Isolate edit-list handling from B pyramid drain differences."""
    file = root / 'loop.heic'
    duration = list(DURATIONS) * 2
    source = frames(8, 0, duration)
    for opened, version in product((0, 1), repeat=2):
        run(work / 'rust', 'write', 'heic', file, 8, 0, 8, 2, -1, 3, 0,
            opened, 0, version, data=source)
        edit = one(one(one(one(file.read_bytes(), b'moov'), b'trak'), b'edts'), b'elst')
        flags, count, length, shift, rate = struct.unpack('>IIIiI', edit)
        require((flags, count, length, rate) == (1, 1, sum(duration), 65536), 'repeat edit')
        require(shift > 0 if version == 0 else shift == 0, 'loop media start')
        for name in ('rust', 'reference'):
            # libheif 1.23.7 supports repetition only for zero-start edits.
            fallback = name == 'reference' and version == 0
            header = f'64 64 1000 1000 {0 if fallback else 2}\n'.encode()
            result = run(work / name, 'read', 'heic', file, 8, 0, 1, 2 * len(duration))
            require(result.stdout == header + source * (1 if fallback else 2), 'loop playback')


def check_limits(work, root):
    """Exercise every legal B-pyramid size, a CRA and an incomplete final group."""
    file = root / 'pyramid.heic'
    buf = io.StringIO()
    out = csv.writer(buf, lineterminator='\n')
    out.writerow(('depth', 'alpha', 'max_b', 'interval', 'frames', 'sync_decode_order',
                  'cra', 'rasl', 'b_pictures', 'reference_b', 'shift', 'alpha_shift',
                  'rust', 'ffmpeg'))
    for depth, count in product((8, 10, 12), range(2, 17)):
        interval = 2 * (count + 1)
        duration = [DURATIONS[i % len(DURATIONS)] for i in range(interval + 3)]
        raw = frames(depth, 1, duration)
        size = len(raw) // len(duration)
        expected = [raw[i+4:i+size] for i in range(0, len(raw), size)]
        run(work / 'rust', 'write', 'heic', file, depth, 1, interval, 1, -1, count, 0,
            1, 1, 0, data=raw)
        require(read(work / 'rust', file, depth, 1, 1, 64, 64, 1000, 1) ==
                (duration, expected, 0), f'open GOP tail at {depth} bits, B={count}')
        stats = inspect(file, depth, 1, 64, 64, 1000, duration, expected, 0,
                        interval, 1, 1, 'rust')
        require(stats[2] == count, 'expected a complete group of leading pictures')
        out.writerow((depth, 1, count, interval, len(duration), *stats, 'exact', 'exact'))
    return buf.getvalue().encode()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--heic-data', type=Path, default=ROOT / 'target/heic-public/data')
    ap.add_argument('--diagnostic-reader', type=Path, help='optional extra reader, never replaces libheif')
    ap.add_argument('--limits', action='store_true', help='also sweep B pyramid sizes 2 through 16')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    require(sys.byteorder == 'little', 'little-endian worker required')
    cases = [('synthetic', w, d, a, o, b, v)
             for w, d, a, o, b, v in product(('rust', 'reference'), (8, 10, 12),
                                             (0, 1), (0, 1), (0, 1), (0, 1))
             if w == 'rust' or v == 1]
    cases.extend(('image-sequence.heics', 'rust', 8, 0, o, b, v)
                 for o, b, v in product((0, 1), repeat=3))
    buf = io.StringIO()
    out = csv.writer(buf, lineterminator='\n')
    out.writerow(HEADER)
    failures = 0
    with TemporaryDirectory(dir=args.work) as tmp:
        check_loops(args.work, Path(tmp))
        print('4 loop controls checked', flush=True)
        if args.limits:
            limits = check_limits(args.work, Path(tmp))
            if args.check:
                require(limits == LIMITS.read_bytes(), 'B pyramid limits changed')
            (args.work / LIMITS.name).write_bytes(limits)
            print('45 B pyramid limits checked', flush=True)
        for i, case in enumerate(cases, 1):
            try:
                out.writerow(check(args, Path(tmp), *case))
            except (ValueError, subprocess.TimeoutExpired) as exc:
                failures += 1
                print(case, str(exc)[-350:], file=sys.stderr, flush=True)
            if i % 8 == 0:
                print(i, 'files checked', flush=True)
    require(not failures, f'{failures} unexpected differences')
    data = buf.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'open GOP report changed')
    (args.work / BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
