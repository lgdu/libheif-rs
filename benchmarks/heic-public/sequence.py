#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify the pinned 24-frame HEIC animation against libheif and native FFmpeg."""
import argparse
import csv
from hashlib import sha256
import io
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from corpus import ROOT, WORK, manifest, prepare, require
from replay import invoke

BASELINE = ROOT / 'docs/heic-sequence.csv'
TRACK = (1, 640, 480, 1000, 2000, 12288)
COUNT = 24
LAYOUT = (640, 480, 8, 420)
PLANE_BYTES = (640*480, 320*240, 320*240)


def numbers(stream):
    return tuple(map(int, stream.readline().split()))


def worker(name, path, mode, threads=1):
    data, error = invoke(name, path, threads, mode)
    require(data, f'{name}/{mode}: {error}')
    out = io.BytesIO(data)
    require(numbers(out) == TRACK, f'{name}/{mode}: unexpected track or clock')
    return out


def ffmpeg(path):
    # In this fixture stream 0 is the still cover. Preserve the HEVC
    # decoder's full-range native format without filtering or frame sync.
    def probe(*fields):
        return json.loads(subprocess.check_output(
            ['ffprobe', '-v', 'error', '-select_streams', '1', '-of', 'json', *fields, path],
            timeout=90))

    info = probe('-show_streams', '-show_packets', '-show_data_hash', 'sha256')
    stream, = info['streams']
    require((stream['index'], int(stream['id'], 0), stream['codec_name'], stream['codec_tag_string'],
             stream['time_base'], stream['duration_ts'], int(stream['nb_frames'])) ==
            (1, 1, 'hevc', 'hvc1', '1/12288', 24576, COUNT), 'unexpected FFmpeg video stream')
    frames = probe('-show_frames')['frames']
    require(len(info['packets']) == len(frames) == COUNT, 'unexpected FFmpeg sample/frame count')
    pixels = subprocess.check_output(
        ['ffmpeg', '-v', 'error', '-xerror', '-threads', '1', '-c:v', 'hevc', '-i', path,
         '-map', '0:1', '-an', '-fps_mode', 'passthrough', '-c:v', 'rawvideo',
         '-pix_fmt', '+yuvj420p', '-f', 'rawvideo', '-'], timeout=90)
    return info['packets'], frames, io.BytesIO(pixels)


def compare_sample(index, source, packet, frame, rust, reference):
    pts, dt, size, sync = numbers(rust)
    require((pts, dt, sync) == (index*1024, 1024, int(index == 0)), f'frame {index}: Rust timing')
    require(size > 0 and numbers(reference) == (dt, size), f'frame {index}: libheif packet')
    require((packet['pts'], packet['dts'], packet['duration'], int(packet['size']),
             int('K' in packet['flags'])) == (pts, pts, dt, size, sync),
            f'frame {index}: FFmpeg packet timeline')
    require((frame['pts'], frame['duration'], frame['key_frame'], frame['pkt_pos'],
             frame['width'], frame['height'], frame['pix_fmt'], frame['color_range']) ==
            (pts, dt, sync, packet['pos'], 640, 480, 'yuvj420p', 'pc'),
            f'frame {index}: FFmpeg decoded timing or format')
    offset = int(packet['pos'])
    sample = rust.read(size)
    digest = sha256(sample).hexdigest()
    require(offset >= 0 and len(sample) == size and
            sample == reference.read(size) == source[offset:offset+size] and
            packet['data_hash'] == 'SHA256:'+digest, f'frame {index}: packet bytes')
    return dict(index=index, pts=pts, duration=dt, timescale=TRACK[-1], sync=sync,
                width=LAYOUT[0], height=LAYOUT[1], bits=LAYOUT[2], sampling=LAYOUT[3],
                sample_bytes=size, sample_sha256=digest)


def compare_pixels(row, outputs, ff):
    i = row['index']
    for name, stream in outputs.items():
        require(numbers(stream) == (row['pts'], row['duration'], *LAYOUT),
                f'frame {i}: {name} decoded timing or format')
    digest = sha256()
    for channel, size in zip(('Y', 'Cb', 'Cr'), PLANE_BYTES):
        plane = ff.read(size)
        require(len(plane) == size, f'frame {i}: short FFmpeg {channel}')
        for name, stream in outputs.items():
            require(stream.read(size) == plane, f'frame {i}: {name} differs from FFmpeg on {channel}')
        digest.update(plane)
    row.update(yuv_sha256=digest.hexdigest(), libheif_ffmpeg='same',
               rust_libheif='same', rust_ffmpeg='same', threads_1_4_equal='True')


def compare(path):
    source = path.read_bytes()
    packets, frames, pixels = ffmpeg(path)
    rust = worker('rust', path, 'packets')
    reference = worker('reference', path, 'packets')
    outputs = {f'{name}/{threads}': worker(name, path, 'sequence', threads)
               for name in ('rust', 'reference') for threads in (1, 4)}
    rows = []
    for i, (packet, frame) in enumerate(zip(packets, frames, strict=True)):
        row = compare_sample(i, source, packet, frame, rust, reference)
        compare_pixels(row, outputs, pixels)
        rows.append(row)
    require(not any(s.read(1) for s in (rust, reference, pixels, *outputs.values())),
            'extra sample or decoded data after frame 24')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=WORK/'data')
    parser.add_argument('--download', action='store_true', help='fetch the pinned public sample')
    parser.add_argument('--output', type=Path, default=WORK/'sequence.csv')
    parser.add_argument('--check', action='store_true', help='also verify all recorded hashes')
    args = parser.parse_args()
    require(args.output.resolve() != BASELINE.resolve(), 'do not overwrite the baseline')
    sample, = [r for r in manifest() if r['category'] == 'sequence']
    (_, path), = prepare([sample], args.data, args.download)
    rows = compare(path)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output.parent) as tmp:
        report = Path(tmp)/'sequence.csv'
        with report.open('w', encoding='utf-8', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(rows)
        if args.check:
            require(report.read_bytes() == BASELINE.read_bytes(), 'HEIC sequence baseline changed')
        report.replace(args.output)
    print(f'{len(rows)} HEVC packets and frames, 24576/12288 s, {sum(PLANE_BYTES)*len(rows)} '
          'native YUV bytes exact with libheif (1/4 threads) and FFmpeg (1 thread)')


if __name__ == '__main__':
    main()
