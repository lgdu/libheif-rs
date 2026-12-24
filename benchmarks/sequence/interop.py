#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare sequence writers and readers without distributing any media."""
import argparse
import csv
import io
import json
from itertools import product
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]
DURATIONS = (40, 40, 17, 83, 31, 31, 31, 20, 41)
BASELINE = ROOT / 'docs/sequence-encode.csv'
FIELDS = ('codec', 'writer', 'reader', 'depth', 'alpha', 'quality', 'keyint', 'plays',
          'frames', 'media_ticks', 'sync_zero_based', 'threads', 'timing', 'plane_bytes',
          'lossless_source', 'rust_seeks', 'replayed_frames')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def frames(depth, alpha, durations=DURATIONS):
    """Generate changing Y, Cb, Cr and coverage with nonzero low bits."""
    size = 6144 + 4096 * alpha
    code = 'B' if depth == 8 else 'H'
    mask = (1 << depth) - 1
    buf = bytearray()
    for i, dt in enumerate(durations):
        samples = [(j * 7 + (j // 64) * 19 + i * (3 + j % 9)) & mask for j in range(size)]
        buf.extend(struct.pack(f'<I{size}{code}', dt, *samples))
    return bytes(buf)


def run(binary, *args, data=b''):
    result = subprocess.run([binary, *map(str, args)], input=data, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=180)
    if result.returncode:
        raise ValueError(f'{binary.name} {args} failed ({result.returncode}) '
                         f'{result.stderr.decode(errors="replace")[-500:]}')
    return result


def check(work, folder, codec, writer, depth, alpha, keyint, plays, quality, source,
          trace_hevc=False):
    reader = 'reference' if writer == 'rust' else 'rust'
    file = folder / f'output.{codec}'
    args = (codec, file, depth, alpha)
    run(work / writer, 'write', *args, keyint, plays, quality, data=source)
    if trace_hevc and codec == 'heic' and writer == 'rust':
        # Check the actual SPS trailing bits on both tracks. Some HEVC
        # decoders tolerate a misplaced VUI flag and still return pixels.
        run(Path('ffmpeg'), '-v', 'error', '-xerror', '-ignore_editlist', '1', '-i', file,
            '-map', '0:v', '-c:v', 'copy', '-bsf:v', 'trace_headers', '-f', 'null', '-')
    header = f'64 64 1000 1000 {plays or 0xffffffff}\n'.encode()
    size = len(source) // len(DURATIONS)
    expected = None
    sync = None
    for threads, name in product((1, 4), (writer, reader)):
        r = run(work / name, 'read', *args, threads)
        require(r.stdout.startswith(header), f'{name} clock/plays {r.stdout[:24]!r}')
        raw = r.stdout[len(header):]
        require(len(raw) == len(source), f'{name} output length {len(raw)} vs {len(source)}')
        times = tuple(struct.unpack_from('<I', raw, pos)[0] for pos in range(0, len(raw), size))
        require(times == DURATIONS, f'{name} durations {times}')
        require(expected is None or raw == expected, f'{name} decoded planes differ')
        require(quality != -1 or raw == source, f'{name} lossless pixels differ from input')
        expected = raw
        if name == 'rust':
            positions = json.loads(r.stderr.decode().splitlines()[-1])
            require(sync is None or positions == sync, 'inconsistent sync samples')
            sync = positions
            if writer == 'rust':
                require(sync == list(range(0, len(DURATIONS), keyint)), f'wrong sync positions {sync}')
    replayed = 0
    if plays != 1:
        # Verify the actual edit list separately from single-pass decoding.
        # Bound both readers to two presentations on infinite sequences.
        replayed = 2 * len(DURATIONS)
        for name in (writer, reader):
            r = run(work / name, 'read', *args, 1, replayed)
            require(r.stdout == header + expected * 2, f'{name} repeated playback differs')
    return [codec, writer, reader, depth, alpha, 'lossless' if quality == -1 else quality,
            keyint, plays or 'infinite', len(DURATIONS), sum(DURATIONS),
            ' '.join(map(str, sync)), '1 4', 'exact', 'exact', 'exact' if quality == -1 else 'n/a',
            4 * len(DURATIONS), replayed]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--output', type=Path)
    ap.add_argument('--check', action='store_true')
    ap.add_argument('--trace-hevc', action='store_true',
                    help='also check HEVC header syntax with FFmpeg trace_headers')
    args = ap.parse_args()
    require(sys.byteorder == 'little', 'reference plane worker requires a little-endian host')
    report = io.StringIO()
    csv_out = csv.writer(report, lineterminator='\n')
    csv_out.writerow(FIELDS)
    cases = ((1, 1, -1), (3, 2, -1), (4, 0, -1), (3, 1, 75))
    failures = 0
    count = 0
    with TemporaryDirectory(dir=args.work) as tmp:
        for depth, alpha in product((8, 10, 12), (0, 1)):
            source = frames(depth, alpha)
            for codec, case, writer in product(('heic', 'avif'), cases, ('rust', 'reference')):
                count += 1
                try:
                    csv_out.writerow(check(args.work, Path(tmp), codec, writer, depth, alpha,
                                           *case, source, trace_hevc=args.trace_hevc))
                except (ValueError, subprocess.TimeoutExpired) as err:
                    print(codec, writer, depth, alpha, case, err, file=sys.stderr, flush=True)
                    failures += 1
    require(not failures, f'{failures}/{count} interop cases failed')
    data = report.getvalue().encode()
    if args.check:
        require(data == BASELINE.read_bytes(), 'unexpected sequence interop report')
    (args.output or args.work / 'sequence-encode.csv').write_bytes(data)
    print(f'{count} files, {count * len(DURATIONS)} frames, two decoders at 1/4 threads, '
          f'{count * 4 * len(DURATIONS)} Rust seeks passed')


if __name__ == '__main__':
    main()
