#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare v1-v3 sequence options and both readers on lossless profiles."""

import argparse
import csv
import io
import json
from itertools import product
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from interop import ROOT, frames, require, run

TOOLS = ('rust', 'reference')
MODES = (
    'null',
    'default',
    'v1',
    'v2',
    'drop',
    'video',
    'image-on-video',
    'intra',
    'bounded',
    'unrestricted',
    'limited',
    'average',
    'nearest',
)
TIMES = (100, 250, 400, 100, 250, 400, 100)


def save(work, name, headers, rows, check):
    buf = io.StringIO()
    table = csv.writer(buf, lineterminator='\n')
    table.writerow(headers.split())
    table.writerows(rows)
    path = work / (name + '.csv')
    path.write_bytes(buf.getvalue().encode())
    if check:
        require(path.read_bytes() == (ROOT / 'docs' / path.name).read_bytes(), name + ' changed')


def copies(work):
    for dest, src in product(range(5), ['null', *range(5)]):
        rows = [run(work / tool, 'profile-copy', 'avif', '-', dest, 0, src).stdout for tool in TOOLS]
        require(rows[0] == rows[1], f'copy v{src} to {dest} differs')
        fields = rows[0].decode().split()
        require(len(fields) == 11 and int(fields[0]) == dest, 'copy version')
        yield [dest, src, *fields[1:], 'same']


def durations(mode):
    # Keep unrestricted CFR in the cross-reader matrix. The VFR combination
    # has a separate, mandatory check of the upstream composition table.
    return (100,) * len(TIMES) if mode == 'unrestricted' else TIMES


def generated(depth, mode):
    alpha = mode in ('null', 'default', 'v1', 'v2', 'drop')
    save = alpha and mode not in ('v2', 'drop')
    if mode not in ('nearest', 'average'):
        return alpha, save, frames(depth, alpha, durations(mode)), frames(depth, save, durations(mode))
    code = 'B' if depth == 8 else 'H'
    raw = bytearray()
    expected = bytearray()
    for t, dt in enumerate(TIMES):
        v = [(j * 5 + (j // 64) * 17 + 13 * t + 97 * (j // 4096)) % (1 << depth) for j in range(12288)]
        raw.extend(struct.pack(f'<I12288{code}', dt, *v))
        out = v[:4096]
        for k in (4096, 8192):
            for y in range(0, 64, 2):
                for x in range(0, 64, 2):
                    i = k + y * 64 + x
                    out.append(
                        v[i] if mode == 'nearest' else (v[i] + v[i + 1] + v[i + 64] + v[i + 65] + 2) // 4
                    )
        expected.extend(struct.pack(f'<I6144{code}', dt, *out))
    return False, False, bytes(raw), bytes(expected)


def case(work, path, codec, writer, depth, mode, source):
    alpha, save, data, expected = source
    run(work / writer, 'profile-write', codec, path, depth, int(alpha), mode, data=data)
    args = 'profile-read', codec, path, depth, int(save), mode
    rust, ref = [run(work / r, *args) for r in TOOLS]
    sync = json.loads(rust.stderr.splitlines()[-1])
    handler = 'vide' if mode in ('video', 'image-on-video') else 'pict'
    head = f'{handler} 90000\n'.encode()
    require(rust.stdout.startswith(head) and ref.stdout.startswith(head), 'handler or timescale')
    require(rust.stdout == ref.stdout, f'readers differ {rust.stdout[:32]} {ref.stdout[:32]}')
    rest = rust.stdout[len(head) :]
    stride = len(expected) // len(TIMES)
    values = []
    tags = []
    for dt in durations(mode):
        tag, rest = rest.split(b'\n', 1)
        tags.append(tag)
        frame, rest = rest[:stride], rest[stride:]
        require(len(frame) == stride and int.from_bytes(frame[:4], 'little') == dt, 'time')
        values.append(frame[4:])
    require(not rest and len(set(tags)) == 1, 'unexpected frames or NCLX switch')
    payload = b''.join(values)
    original = b''.join(expected[i + 4 : i + stride] for i in range(0, len(expected), stride))
    code = 'B' if depth == 8 else 'H'
    diff = max(
        abs(x[0] - y[0])
        for x, y in zip(struct.iter_unpack('<' + code, payload), struct.iter_unpack('<' + code, original))
    )
    require(tags[0] == (b'1 13 6 0' if mode == 'limited' else b'1 13 6 1'), 'NCLX')
    require(
        mode == 'limited' or (mode == 'nearest' and writer == 'reference') or not diff,
        'unexpected lossless mismatch',
    )
    require(sync and sync[0] == 0, 'not independently decodable')
    if mode == 'intra' or (codec == 'heic' and depth > 8 and mode not in ('bounded', 'unrestricted')):
        require(len(sync) == len(TIMES), 'intra sync')
    return [
        codec,
        writer,
        depth,
        mode,
        handler,
        int(save),
        len(TIMES),
        ' '.join(map(str, sync)),
        tags[0].decode(),
        diff,
        'same',
    ], payload


def profiles(work):
    with TemporaryDirectory(dir=work) as d:
        for codec, depth, mode in product(('avif', 'heic'), (8, 10, 12), MODES):
            print(codec, depth, mode, flush=True)
            source = generated(depth, mode)
            results = [
                case(work, Path(d) / (w + '.' + codec), codec, w, depth, mode, source) for w in TOOLS
            ]
            code = 'B' if depth == 8 else 'H'
            a, b = [struct.iter_unpack('<' + code, r[1]) for r in results]
            between = max(abs(x[0] - y[0]) for x, y in zip(a, b))
            for row, _ in results:
                yield [*row, between]


def reordered_vfr(work):
    # The C++ encoder computes composition offsets from the last submitted
    # duration, not accumulated durations (track_visual.cc). Check the
    # discrepancy explicitly. Do not weaken the Rust reader's POC check.
    with TemporaryDirectory(dir=work) as d:
        for depth, writer in product((8, 10, 12), TOOLS):
            path = Path(d) / 'reordered.heic'
            src = frames(depth, False, TIMES)
            args = ['heic', str(path), str(depth), '0', 'unrestricted']
            run(work / writer, 'profile-write', *args, data=src)
            ref = run(work / 'reference', 'profile-read', *args)
            rust = subprocess.run([work / 'rust', 'profile-read', *args], capture_output=True, timeout=180)
            head, stream = ref.stdout.split(b'\n', 1)
            require(head == b'pict 90000', 'handler')
            stride = len(src) // len(TIMES)
            times = []
            for i in range(len(TIMES)):
                tag, stream = stream.split(b'\n', 1)
                require(tag == b'1 13 6 1', 'color')
                require(stream[4:stride] == src[i * stride + 4 : (i + 1) * stride], 'picture order')
                times.append(int.from_bytes(stream[:4], 'little'))
                stream = stream[stride:]
            require(not stream, 'extra output')
            if writer == 'rust':
                require(
                    tuple(times) == TIMES and rust.returncode == 0 and rust.stdout == ref.stdout, 'Rust VFR'
                )
                result = 'same'
            else:
                require(sorted(times) == sorted(TIMES) and tuple(times) != TIMES, 'upstream timing changed')
                require(rust.returncode == 1 and b'HEVC output sample order' in rust.stderr, 'POC check')
                result = 'rejected-order'
            yield [writer, depth, ' '.join(map(str, TIMES)), ' '.join(map(str, times)), 'same', result]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    save(
        args.work,
        'sequence-option-copy',
        'dst src profile color_version down up strict gop min max alpha kind result',
        copies(args.work),
        args.check,
    )
    save(
        args.work,
        'sequence-reordered-vfr',
        'writer depth source_ticks reference_ticks reference_pixels rust',
        reordered_vfr(args.work),
        args.check,
    )
    save(
        args.work,
        'sequence-profiles',
        'codec writer depth mode handler alpha frames sync nclx max_source_delta readers max_writer_delta',
        profiles(args.work),
        args.check,
    )


if __name__ == '__main__':
    main()
