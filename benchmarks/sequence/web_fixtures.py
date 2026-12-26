#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Prepare WebCodecs inputs and tightly packed native libheif Y/Cb/Cr references.

Run benchmarks/sequence/build.sh first. The public files come from the existing
HEIC corpus cache. Only the local work directory receives media or raw pixels.
"""
import argparse
import csv
from hashlib import sha256
from itertools import accumulate
import json
import os
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory

from composition import cover, timings, unpack
from interop import DURATIONS, ROOT, frames, require, run
from profiles import save

sys.path.insert(0, str(ROOT / 'benchmarks/heic-public'))
from corpus import WORK, manifest, prepare

# Source signaling for the selected *item or track* if the browser omits
# color metadata. The sequence24 primary item has a different matrix.
SDR = dict(matrix='smpte170m', fullRange=True, transfer='iec61966-2-1', primaries='bt709')
SOURCE_COLORS = {
    'example': dict(matrix=None, fullRange=False, transfer=None, primaries=None),
    'pq10': dict(matrix='bt2020-ncl', fullRange=True, transfer='pq', primaries='bt2020'),
    'sequence24': dict(SDR, matrix='bt709'),
}


def native_worker(tmp, prefix):
    # Reuse the P11 native planar reader. Its decode command needs only
    # libde265, so no optional P11 encoder plugins are required.
    lib = prefix / 'lib'
    version = run(Path('pkg-config'), '--modversion', lib / 'pkgconfig/libheif.pc')
    require(version.stdout.strip() == b'1.23.7', 'expected libheif 1.23.7')
    binary = tmp / 'native'
    run(Path(os.getenv('CXX', 'c++')), '-std=c++17', '-O2', '-I', prefix / 'include',
        Path(__file__).with_name('alt_reference.cc'), '-L', lib,
        f'-Wl,--disable-new-dtags,-rpath,{lib}',
        f'-Wl,-rpath-link,{lib}:{os.getenv("LD_LIBRARY_PATH", "")}', '-lheif', '-o', binary)
    return binary


def reference(native, path, name, width, height, depth, durations=(0,), scale=1000,
              expected=None, hashes=None):
    kind = 'still' if durations == (0,) else 'movie'
    raw = native.parent / 'native.bin'
    run(native, 'decode', kind, 'libde265', path, raw, 1)
    data = raw.read_bytes()
    size = width * height * 3 // 2 * (1 if depth == 8 else 2)
    header = struct.Struct('<6I')
    require(len(data) == len(durations) * (header.size + size), f'{name} native length')
    pictures, clock = [], []
    ticks = 0
    start = 0
    for i, dt in enumerate(durations):
        pos = i * (header.size + size)
        require(header.unpack_from(data, pos) == (width, height, 1, depth, dt, 0),
                f'{name} native layout or duration at {i}')
        frame = data[pos + header.size:pos + header.size + size]
        if hashes is not None:
            require(sha256(frame).hexdigest() == hashes[i], f'{name} public frame {i}')
        pictures.append(frame)
        # Round presentation boundaries once so non-integral periods do not drift.
        ticks += dt
        end = (ticks * 1_000_000 + scale // 2) // scale
        clock.append(dict(timestamp=start, duration=end - start))
        start = end
    pixels = b''.join(pictures)
    require(expected is None or pixels == expected, f'{name} native pixels differ')
    dest = path.with_name(name + '.yuv')
    dest.write_bytes(pixels)
    return dict(name=name, kind=kind, file=path.name, reference=dest.name, width=width,
                height=height, depth=depth, chroma=420, frames=clock,
                sourceColorSpace=SOURCE_COLORS.get(name, SDR))


def synthetic(native, writer, output):
    for name, depth, b, poster in [('vfr8', 8, 0, 8), ('b8', 8, 2, 0), ('b10', 10, 2, 10)]:
        path = output / (name + '.heic')
        still = cover(poster)
        run(writer, 'write', 'heic', path, depth, 0, 6 if b else 3, 1, 75, b, poster,
            data=still + frames(depth, 0))
        (steps, offsets), = timings(path, 0)
        pts = list(accumulate(DURATIONS, initial=0))[:-1]
        require(steps == DURATIONS and bool(offsets) == bool(b), f'{name} timing tables')
        if b:
            require(min(offsets) < 0 < max(offsets) and
                    sorted(t + d for t, d in zip(pts, offsets, strict=True)) == pts,
                    f'{name} signed composition offsets')
        # Decode the independent primary item and track in the same container.
        if poster:
            yield reference(native, path, f'cover{poster}', 128, 64, poster, expected=still)
        decoded = run(writer, 'read', 'heic', path, depth, 0, 1).stdout
        header, body = decoded.split(b'\n', 1)
        dt, pictures = unpack(body, depth, 0, len(DURATIONS))
        require(header == b'64 64 1000 1000 1' and dt == DURATIONS, f'{name} Rust clock')
        yield reference(native, path, name, 64, 64, depth, DURATIONS, expected=b''.join(pictures))


def public(native, output, data, download):
    rows = {(r['source'], r['path']): r for r in manifest()}
    for source, file, name, w, h, bits in [
        ('libheif', 'examples/example.heic', 'example', 1280, 854, 8),
        ('heic.fyi', 'basic-8bit-srgb.heic', 'srgb8', 1600, 1200, 8),
        ('heic.fyi', 'hdr-pq-10bit-bt2020.heic', 'pq10', 1600, 1200, 10),
        ('heic.fyi', 'image-sequence.heics', 'sequence24', 640, 480, 8),
    ]:
        (row, original), = prepare([rows[source, file]], data, download)
        path = output / (name + '.heic')
        path.write_bytes(original.read_bytes())
        if row['category'] == 'sequence':
            with (ROOT / 'docs/heic-sequence.csv').open(encoding='utf-8', newline='') as stream:
                hashes = [r['yuv_sha256'] for r in csv.DictReader(stream)]
            require(len(hashes) == 24, 'public sequence baseline')
            yield reference(native, path, name, w, h, bits, (1024,) * 24, 12288, hashes=hashes)
        else:
            yield reference(native, path, name, w, h, bits)


def ffmpeg_rows(output, cases):
    version = run(Path('ffmpeg'), '-version').stdout.decode().split()[2]
    for case in cases:
        path = output / case['file']
        name, frames = case['name'], case['frames']
        # These files put the primary item first. A coexisting sequence is
        # stream 1, except b8 which contains only the track.
        stream = int(case['kind'] == 'movie' and name != 'b8')
        fields = 'stream=width,height,time_base,pix_fmt:frame=pts,pict_type'
        probe = run(Path('ffprobe'), '-v', 'error', '-select_streams', stream,
                    '-show_entries', fields, '-of', 'json', path)
        info = json.loads(probe.stdout)
        meta, = info['streams']
        width, height, depth = case['width'], case['height'], case['depth']
        formats = ('yuv420p', 'yuvj420p') if depth == 8 else ('yuv420p10le',)
        require((meta['width'], meta['height']) == (width, height) and
                meta['pix_fmt'] in formats, f'{name} FFmpeg native layout')
        # FFmpeg 7.1 may report a fixed duration for reordered VFR frames.
        # Check display PTS here. libheif durations are checked against stts above.
        num, den = map(int, meta['time_base'].split('/'))
        pts = [(f['pts'] * num * 1_000_000 + den // 2) // den for f in info['frames']]
        require(pts == [f['timestamp'] for f in frames], f'{name} FFmpeg PTS')
        b_count = sum(f['pict_type'] == 'B' for f in info['frames'])
        require(bool(b_count) == (name in ('b8', 'b10')), f'{name} B pictures')
        decoded = run(Path('ffmpeg'), '-v', 'error', '-xerror', '-threads', 1, '-c:v', 'hevc',
                      '-i', path, '-map', f'0:{stream}', '-fps_mode', 'passthrough',
                      '-enc_time_base', 'demux', '-pix_fmt', '+' + meta['pix_fmt'],
                      '-f', 'rawvideo', '-').stdout
        native = (output / case['reference']).read_bytes()
        require(decoded == native, f'{name} FFmpeg pixels differ from libheif')
        yield (name, case['kind'], path.stat().st_size, width, height, depth, len(frames), b_count,
               '1.23.7', version, 'exact', len(native), sha256(native).hexdigest(), 'exact')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/sequence-interop')
    parser.add_argument('--output', type=Path, default=ROOT / 'target/webcodecs/fixtures')
    prefix = os.getenv('HEIF_PREFIX', ROOT / 'target/libheif-bench/install')
    parser.add_argument('--prefix', type=Path, default=Path(prefix))
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--download', action='store_true', help='fetch pinned heic.fyi files')
    parser.add_argument('--ffmpeg', action='store_true',
                        help='check FFmpeg native pixels and PTS and write ../web-native.csv')
    parser.add_argument('--check', action='store_true',
                        help='also compare the FFmpeg report with docs/web-native.csv')
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'native planar reader requires a little-endian host')
    args.output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output) as tmp:
        native = native_worker(Path(tmp), args.prefix.resolve())
        cases = list(synthetic(native, args.work / 'rust', args.output))
        cases.extend(public(native, args.output, args.data, args.download))
    (args.output / 'manifest.json').write_text(json.dumps(cases, indent=2) + '\n', encoding='utf-8')
    print(f'{len(cases)} cases, {sum(len(c["frames"]) for c in cases)} native frames')
    if args.ffmpeg or args.check:
        require(args.output.parent.resolve() != ROOT / 'docs', 'do not overwrite the baseline')
        save(args.output.parent, 'web-native',
             'case kind file_bytes width height depth frames b_frames libheif ffmpeg '
             'pts_us yuv_bytes yuv_sha256 libheif_ffmpeg', ffmpeg_rows(args.output, cases),
             args.check)
        print('FFmpeg native pixels and presentation timestamps match all cases')


if __name__ == '__main__':
    main()
