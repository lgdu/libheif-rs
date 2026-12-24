#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay HEIC frame and timestamp seeks against sequential decoding and FFmpeg."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
import io
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from corpus import HERE, ROOT, WORK, download, manifest, prepare, require, verify
from sequence import numbers

BASELINE = ROOT/'docs/heic-seek.csv'
GALLERY = 'https://nokiatech.github.io/heif/content/'


def indices(row, key):
    values = list(map(int, row[key].split()))
    require(values == sorted(set(values)) and values and values[0] == 0
            and values[-1] < int(row['frames']), f'invalid {key} table')
    return values


def inventory():
    with (HERE/'seek-samples.csv').open(newline='', encoding='utf-8') as f:
        rows = list(csv.DictReader(f))
    hashes = set()
    for r in rows:
        require(r['source'] in ('heic.fyi', 'nokia', 'conformance')
                and re.fullmatch(r'[A-Za-z0-9_-]+\.heics?', r['path'])
                and re.fullmatch(r'[a-f0-9]{64}', r['sha256']) and r['sha256'] not in hashes
                and 0 < int(r['frames']) <= 256 and 0 < int(r['bytes']) <= 16 << 20,
                f'unexpected input {r["path"]}')
        require(set(indices(r, 'restart')) <= set(indices(r, 'sync')), 'undeclared restart')
        hashes.add(r['sha256'])
    return rows


def source(r, root, fetch):
    group, name, size, digest = r['source'], r['path'], int(r['bytes']), r['sha256']
    if group == 'heic.fyi':
        item, = [x for x in manifest() if (x['source'], x['path']) == (group, name)]
        (_, path), = prepare([item], root, fetch)
    else:
        path = root/group/name
        if fetch:
            download(GALLERY+group+'/'+name, path, size, digest)
    verify(path, size, digest)
    return path


def ffmpeg(path, stream, fmt, timestamp=None):
    # Input -ss exercises demuxer/codec restart. Do not seek the still cover.
    start = ['-ss', timestamp] if timestamp is not None else []
    limit = ['-frames:v', '2'] if start else []
    return subprocess.check_output(
        ['ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-threads', '1', '-c:v', 'hevc',
         *start, '-i', path, '-map', f'0:{stream}', '-an', '-fps_mode', 'passthrough',
         *limit, '-c:v', 'rawvideo', '-pix_fmt', '+'+fmt, '-f', 'rawvideo', '-'], timeout=120)


def oracle(path, r):
    stream = int(r['stream'])
    n = int(r['frames'])

    def probe(*fields):
        return json.loads(subprocess.check_output(
            ['ffprobe', '-v', 'error', '-select_streams', str(stream), '-of', 'json',
             *fields, path], timeout=120))

    info = probe('-show_streams', '-show_packets')
    s, = info['streams']
    packets = info['packets']
    frames = probe('-show_frames')['frames']
    w, h, scale, fmt = s['width'], s['height'], int(s['time_base'].split('/')[1]), s['pix_fmt']
    require((s['index'], int(s['id'], 0), s['codec_name'], s['codec_tag_string'],
             s['time_base'], int(s['nb_frames'])) ==
            (stream, int(r['track']), 'hevc', 'hvc1', f'1/{scale}', n)
            and len(frames) == len(packets) == n and fmt in ('yuv420p', 'yuvj420p'),
            'unexpected FFmpeg track')
    require([i for i, q in enumerate(packets) if 'K' in q['flags']] == indices(r, 'sync'),
            'packet sync flags differ')
    stride = w*h + 2*((w+1)//2)*((h+1)//2)
    pixels = ffmpeg(path, stream, fmt)
    require(len(pixels) == stride*n, 'wrong FFmpeg byte count')
    pts = 0
    for i, (q, f) in enumerate(zip(packets, frames)):
        require((q['pts'], q['dts'], q['duration'], q['pos'], w, h, fmt) ==
                (pts, pts, f['duration'], f['pkt_pos'], f['width'], f['height'], f['pix_fmt'])
                and f['pts'] == pts and f['duration'] > 0, f'frame {i}: FFmpeg timing')
        # Seek every position, including the last one, and check EOF.
        actual = ffmpeg(path, stream, fmt, q['pts_time'])
        require(actual == pixels[i*stride:(i+2)*stride], f'frame {i}: FFmpeg -ss vs linear')
        pts += f['duration']
    require(pts == s['duration_ts'], 'FFmpeg duration')
    return w, h, scale, frames, stride, pixels


def run(path, threads):
    return subprocess.check_output([WORK/'bin/rust', path, str(threads), 'seek'], timeout=600)


def check_seek(header, frame, declared, restart):
    i, pts, duration, hint, by_number, by_time, by_end = header
    require((pts, duration) == (frame['pts'], frame['duration']), f'frame {i}: Rust timing')
    require((hint, by_number, by_time, by_end) == (declared, restart, restart, restart),
            f'frame {i}: unexpected restart {header}')


def compare(path, r):
    # The worker compares each target and successor to its linear decode,
    # then emits that exact linear baseline in alternating seek order.
    with ThreadPoolExecutor(max_workers=1) as pool:
        reference = pool.submit(oracle, path, r)
        first = run(path, 1)
        require(first == run(path, 4), '1/4-thread results differ')
        w, h, scale, frames, stride, pixels = reference.result()
    data = io.BytesIO(first)
    track, width, height, movie_scale, movie_duration, timescale = numbers(data)
    require((track, width, height, timescale) == (int(r['track']), w, h, scale)
            and movie_duration*scale == movie_scale*sum(f['duration'] for f in frames),
            'track ID, layout or clocks differ')
    n = len(frames)
    require(numbers(data) == (n, int(r['thumbnail'])), 'frame count or thumbnail track')
    sync, starts = indices(r, 'sync'), indices(r, 'restart')
    rows = []
    for step in range(n):
        header = numbers(data)
        i = n-1-step//2 if step % 2 == 0 else step//2
        require(header[0] == i, 'seek order')
        f = frames[i]
        hint = max(k for k in sync if k <= i)
        start = max(k for k in starts if k <= i)
        check_seek(header, f, hint, start)
        yuv = data.read(stride)
        require(yuv == pixels[i*stride:(i+1)*stride], f'frame {i}: Rust vs FFmpeg pixels')
        rows.append(dict(source=r['source'], path=path.name, index=i, pts=f['pts'],
                         duration=f['duration'], timescale=scale, width=w, height=h,
                         sync=int(i in sync), picture=f['pict_type'], declared=hint, start=start,
                         fallback=int(hint != start), successor=i+1 if i+1 < n else 'eof',
                         frame_seek='same', pts_first='same', pts_last='same',
                         ffmpeg_seek='same', threads_1_4_equal='True', yuv_sha256=sha256(yuv).hexdigest()))
    require(not data.read(1), 'extra worker data')
    return sorted(rows, key=lambda x: x['index'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=WORK/'data')
    parser.add_argument('--download', action='store_true', help='fetch missing pinned inputs')
    parser.add_argument('--output', type=Path, default=WORK/'seek.csv')
    parser.add_argument('--check', action='store_true', help='compare to all recorded rows')
    args = parser.parse_args()
    require(args.output.resolve() != BASELINE.resolve(), 'do not overwrite baseline')
    rows = []
    for sample in inventory():
        path = source(sample, args.data, args.download)
        result = compare(path, sample)
        print(path.name, len(result), 'frames, restart samples',
              sorted({x['start'] for x in result}), flush=True)
        rows.extend(result)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output.parent) as tmp:
        file = Path(tmp)/'seek.csv'
        with file.open('w', encoding='utf-8', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(rows)
        if args.check:
            require(file.read_bytes() == BASELINE.read_bytes(), 'HEIC seek results changed')
        file.replace(args.output)
    print(len(rows), 'positions,', 6*len(rows), 'Rust seeks, FFmpeg targets and successors exact')


if __name__ == '__main__':
    main()
