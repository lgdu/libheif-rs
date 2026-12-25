#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""P10.23. Compare compressed bytes and actual visible output separately."""
import argparse
import csv
from fractions import Fraction
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from interop import ROOT, require, run
from dynamic import external, raw_packets

BASELINE = ROOT/'docs/sequence-remux.csv'
SPLIT = 'libavif/tests/data/poc_b_506387278.avif'
CASES = [('avif', 'split'), ('avif', 'resize'), ('heic', 'resize'),
         ('heic', 'future'), ('heic', 'holes'), ('heic', 'resize-hidden'), ('heic', 'C041')]


def digest(body):
    return sha256(body).hexdigest()


def inspect(work, codec, path):
    data = io.BytesIO(run(work/'rust', 'remux-inspect', codec, path).stdout)
    n, count, hz, end = map(int, data.readline().split())
    packets = []
    for _ in range(n):
        desc, w, h, dt, hidden, old, size, rank = map(int, data.readline().split())
        packets.append((desc, w, h, dt, hidden, old, data.read(size), rank))
    frames = []
    for _ in range(count):
        i, pts, dt, w, h, size = map(int, data.readline().split())
        require(size == w*h*3//2 and not packets[i][4], 'unexpected visible sample')
        frames.append((digest(data.read(size)), pts, dt))
    require(not data.read(), 'extra Rust output')
    return packets, frames, hz, end


def golden(name, packets, frames, hz, end):
    if name in ('C041', 'split'):
        hevc = name == 'C041'
        path = ROOT/'docs'/('heic-reorder.csv' if hevc else 'avif-sequence.csv')
        with path.open() as f:
            table = [r for r in csv.DictReader(f) if r['case' if hevc else 'clip'] == name]
        samples = [(r['planes_sha256' if hevc else 'yuv_sha256'], int(r['pts']), int(r['duration']))
                   for r in table]
        if not hevc:
            require([p[5] for p in packets] == [5000, 16000] and
                    [len(p[6]) for p in packets] == [4976, 16024], 'tile boundary')
            joined = b''.join(p[6] for p in packets)
            require([digest(joined[:5000]), digest(joined[5000:])] ==
                    [r['sample_sha256'] for r in table], 'AV1 OBU bytes')
        require(hz == int(table[0]['timescale']) and end == (2000 if hevc else 2), 'public clocks')
    else:
        # Known original display indices, independent of the container timing.
        visible = {'holes': (0, 3, 5), 'future': (0, 1, 2, 3, 5),
                   'resize-hidden': (0, 1, 2, 3, 5)}.get(name, range(6))
        samples = []
        for w in ((64, 96, 64) if name.startswith('resize') else (64,)):
            for i in visible:
                raw = bytes((j*5 + j//w*41 + i*(13+j % 9) + w) % 256 for j in range(w*96))
                samples.append((digest(raw), len(samples)*40, 40))
        require(hz == 1000 and end == 40*len(samples), 'fixture clock')
    require(samples == frames, f'{name} original display sequence')


def reference(work, path, hz):
    p = external(work/'reference', 'dynamic', path.suffix[1:], path, 0, 1, 1)
    stream = io.BytesIO(p.stdout)
    header = stream.readline().split()
    rows = []
    if header:
        require(int(header[3]) == hz, 'libheif clock')
        while data := stream.read(9):
            dt, bits, w, h = struct.unpack('<IBHH', data)
            require(bits == 8, 'libheif depth')
            b = stream.read(w*h*3//2)
            require(len(b) == w*h*3//2, 'libheif truncated output')
            rows.append((digest(b), None, dt))
    return rows, 'error' if p.returncode else 'end'


def ffmpeg(path, hz):
    # Framehash operates on native rawvideo with no automatic resizing or fps filter.
    p = external('ffmpeg', '-v', 'warning', '-nostdin', '-xerror', '-threads', 1, '-i', path,
                 '-map', '0:v:0', '-fps_mode', 'passthrough', '-noautoscale', '-threads:v', 1,
                 '-enc_time_base', f'1:{hz}', '-f', 'framehash', '-hash', 'sha256', '-')
    rows = []
    for line in p.stdout.decode().splitlines():
        if line and not line.startswith('#'):
            _, _, pts, dt, _, value = line.split(',')
            rows.append((value.strip(), int(pts), int(dt)))
    if p.returncode and b'Non-monotonic DTS' in p.stderr:
        return rows, 'dts-error'
    return rows, 'error' if p.returncode else 'end'


def gstreamer(path, hz):
    env = dict(os.environ, LC_ALL='C', GST_DEBUG='qtdemux:2', GST_DEBUG_NO_COLOR='1')
    env.pop('LD_LIBRARY_PATH', None)
    p = subprocess.run(['/usr/bin/python3', Path(__file__).with_name('gst_player.py'), path],
                       env=env, capture_output=True, timeout=30)
    if p.returncode and b'no known streams found' in p.stderr:
        return [], 'no-stream'
    require(p.returncode == 0, f'playbin: {p.stderr[-500:]}')
    end, rows = json.loads(p.stdout)
    if end == 'timeout' and not rows and b'no known streams found' in p.stderr:
        return [], 'no-stream'
    require(end in ('eos', 'no-stream'), f'playbin {end}')
    return [(value, Fraction(t*hz, 10**9), Fraction(dt*hz, 10**9))
            for value, t, dt, _, _ in rows], 'end' if end == 'eos' else end


def compare(expected, observed, hz, lib=False):
    rows, status = observed
    if not rows:
        return (0, status, '-', '-')
    pixel = [r[0] for r in rows]
    src = [r[0] for r in expected]
    equal = pixel == src
    sequence = iter(pixel)
    if status != 'end':
        content = status
    elif equal:
        content = 'exact'
    elif len(rows) > len(src) and all(v in sequence for v in src):
        content = 'extra'
    elif len(rows) < len(src) and pixel == src[:len(rows)]:
        content = 'prefix'
    else:
        content = 'different'

    def clock(col):
        if len(rows) != len(expected):
            return '-'
        return 'exact' if all(abs(a[col]-b[col])*10**9 <= hz
                              for a, b in zip(rows, expected)) else 'different'
    return len(rows), content, '-' if lib else clock(1), clock(2)


def verify(work, source, output, codec, name, handler, original, method):
    packets, expected, hz, end = original
    if method == 'copy':
        b, frames, hidden, edits, size = map(int, run(
            work/'rust', 'export', codec, source, handler, 1, 'true', output).stdout.split())
        require(hidden == sum(p[4] for p in packets) and size == sum(p[5] for p in packets),
                'accounting')
    else:
        run(work/'rust', 'export-lossless', codec, source, handler, 1, 'true', output)
        b, frames, hidden, edits = 1, len(expected), 0, 0
    result, actual, scale, length = inspect(work, codec, output)
    require((b, frames, hz, end) == (1, len(expected), scale, length) and actual == expected,
            'Rust remux presentation')
    if method == 'copy':
        reorder = name == 'resize' and codec == 'avif'
        ordered = sorted(packets, key=lambda p: p[7]) if reorder else packets
        require([r[:5] + (r[6],) for r in result] == [r[:5] + (r[6],) for r in ordered],
                'payload, description, dimensions, decode delta or non-output flag')
        require([r[7] for r in result] == (list(range(frames)) if reorder else [r[7] for r in packets]),
                'physical permutation')
    else:
        require(len(result) == frames and not any(p[4] for p in result), 'hidden output')
    require(all(p[5] == len(p[6]) for p in result), 'remaining split boundary')
    ref = raw_packets(work, output)
    require(ref == [(r[3], r[6]) for r in result], 'libheif packet content')
    info = external('ffprobe', '-v', 'error', '-ignore_editlist', 1, '-select_streams', 'v:0',
                    '-show_packets', '-show_entries', 'packet=size,data_hash',
                    '-show_data_hash', 'sha256', '-of', 'json', output)
    require(not info.returncode and
            [(int(p['size']), p['data_hash']) for p in json.loads(info.stdout)['packets']] ==
            [(len(r[6]), 'SHA256:'+digest(r[6])) for r in result], 'FFprobe packet content')
    return (codec, name, handler, method, len(result), frames, hidden, edits,
            sum(a[0] != b[0] for a, b in zip(result, result[1:])), 'exact', 'exact', 'exact',
            *compare(expected, reference(work, output, hz), hz, True),
            *compare(expected, ffmpeg(output, hz), hz),
            *compare(expected, gstreamer(output, hz), hz))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--avif', type=Path, required=True, help='official samples root')
    ap.add_argument('--heic', type=Path, required=True, help='HEIC reorder sample root')
    ap.add_argument('--check', action='store_true')
    a = ap.parse_args()
    table = io.StringIO()
    write = csv.writer(table, lineterminator='\n')
    write.writerow('codec case handler method packets frames non_output edits switches rust_visible libheif_packets ffprobe_packets libheif_frames libheif_pixels libheif_pts libheif_duration ffmpeg_frames ffmpeg_pixels ffmpeg_pts ffmpeg_duration gst_frames gst_pixels gst_pts gst_duration'.split())
    with TemporaryDirectory(dir=a.work) as tmp:
        for codec, name in CASES:
            src = Path(tmp)/f'{name}.{codec}'
            if name in ('split', 'C041'):
                src = a.avif/SPLIT if codec == 'avif' else a.heic/'conformance/C041.heic'
                require(digest(src.read_bytes()) == (
                    '74cf059d8c910a1b2f510e95d14e3030e3538fba17f3030deaf476f6ed5da1d7' if codec == 'avif'
                    else '7a90757b22d3448267f44cc163e19611961e1228cd67a614b6ac8c4144bf082d'),
                    'public fixture checksum')
            else:
                run(a.work/'rust', 'remux-fixture', codec, src, name)
            original = inspect(a.work, codec, src)
            golden(name, *original)
            for handler in ('pict', 'vide'):
                out = Path(tmp)/f'{name}-{handler}.{codec}'
                methods = ('copy',) if name in ('C041', 'split') else ('copy', 'lossless')
                for method in methods:
                    row = verify(a.work, src, out, codec, name, handler, original, method)
                    print(*row, flush=True)
                    write.writerow(row)
    (a.work/BASELINE.name).write_text(table.getvalue())
    if a.check:
        require(BASELINE.read_text() == table.getvalue(), 'remux behavior changed')


if __name__ == '__main__':
    main()
