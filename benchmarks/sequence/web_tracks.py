#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check software-decoded HEVC tracks, ICC LUTs, byte limits and reuse in Workers."""
import argparse
import csv
import io
import os
from pathlib import Path
import tempfile
from itertools import product

from interop import DURATIONS, ROOT, frames, require, run
from profiles import save
from web_display import MIB, WORK, expected, managed_icc, prepare_tasks, reference, run as runtimes


def word(n):
    return n.to_bytes(4, 'big')


def read(data, offset):
    return int.from_bytes(data[offset:offset + 4], 'big')


def add(data, offset, delta):
    data[offset:offset+4] = word(read(data, offset) + delta)


def shift_chunks(data, delta):
    start = 0
    while (i := data.find(b'stco', start)) >= 0:
        count = read(data, i+8)
        require(read(data, i-4) == 16 + 4 * count, 'unexpected chunk table')
        for j in range(count):
            add(data, i + 12 + j * 4, delta)
        start = i + 12 + count * 4


def prem(data):
    insert = data.index(b'mdia') - 4
    for box in (b'moov', b'trak'):
        add(data, data.index(box) - 4, 20)
    data[insert:insert] = word(20) + b'tref' + word(12) + b'prem' + word(2)
    return data


def combine(first, second):
    """Join independent 8- and 10-bit movie pairs. Keep both Alpha associations."""
    start = first.index(b'moov') - 4
    body = bytearray(second[second.index(b'mdat')-4:second.index(b'moov')-4])
    tracks = bytearray(second[second.index(b'trak')-4:])
    require(tracks.count(b'trak') == tracks.count(b'tkhd') == 2, 'expected two tracks')
    shift_chunks(tracks, start - (second.index(b'mdat')-4))
    for i in (tracks.index(b'tkhd'), tracks.rindex(b'tkhd')):
        add(tracks, i+16, 2)
    add(tracks, tracks.index(b'auxl')+4, 2)
    movie = bytearray(first[start:])
    add(movie, 0, len(tracks))
    add(movie, movie.index(b'mvhd')+100, 2)
    return first[:start] + body + movie + tracks


def track_frames(exe, path, track_id, unpremultiply=False):
    data = run(exe, path, len(DURATIONS), track_id).stdout
    buf = io.BytesIO(data)
    require(buf.readline() == b'1000\n', 'movie timescale')
    pts = 0
    result = []
    for dt in DURATIONS:
        require(buf.readline() == f'64 64 {dt}\n'.encode(), 'dimensions or duration')
        pixels = bytearray(buf.read(64*64*4))
        if unpremultiply:
            for pos in range(0, len(pixels), 4):
                a = pixels[pos+3]
                for j in range(pos, pos+3):
                    pixels[j] = min(255, (pixels[j]*255+a//2)//a) if a else 0
        result.append(expected(64, 64, pixels, pts * 1000, dt * 1000))
        pts += dt
    require(not buf.read(), 'extra pixels')
    return result


def lut_profile(bits, lab):
    """ICC RGB input, nonlinear shapers and 9³ CLUT with a mild channel mix."""
    from PIL import ImageCms
    from struct import pack
    prefix = bytearray(ImageCms.ImageCmsProfile(ImageCms.createProfile('sRGB')).tobytes()[:128])
    prefix[8:12] = bytes([2, 0x10, 0, 0])
    prefix[20:24] = b'Lab ' if lab else b'XYZ '
    prefix[84:100] = bytes(16)
    n = 9
    lut = bytearray(b'mft1' if bits == 8 else b'mft2')
    lut += bytes(4) + bytes([3, 3, n, 0])
    lut += pack('>9i', *(65536 if i % 4 == 0 else 0 for i in range(9)))
    points = 256
    if bits == 16:
        lut += pack('>HH', points, points)

    def encode(value):
        return round(value).to_bytes(bits // 8, 'big')

    peak = (1 << bits) - 1
    for _ in range(3):
        for i in range(points):
            lut += encode(peak * (i / (points-1)) ** 2.2)
    for r, g, b in product((i/(n-1) for i in range(n)), repeat=3):
        xyz = (.42*r+.39*g+.1542*b, .25*r+.65*g+.10*b, .035*r+.12*g+.6699*b)
        if lab:
            def f(v):
                return v ** (1/3) if v > (6/29)**3 else ((29/3)**3*v+16)/116
            x, y, z = [f(v / white) for v, white in zip(xyz, (.9642, 1, .8249))]
            for v in ((116*y-16) * 2.55, 500*(x-y)+128, 200*(y-z)+128):
                lut += encode(v if bits == 8 else v*256)
        else:
            for v in xyz:
                lut += encode(v * (1 << (bits-1)))
    for _ in range(3):
        for i in range(points):
            lut += encode(peak * i / (points-1))
    white = b'XYZ ' + bytes(4) + pack('>iii', 63190, 65536, 54061)
    tags = word(2) + b'wtpt' + word(156) + word(20) + b'A2B0' + word(176) + word(len(lut))
    profile = prefix + tags + white + lut
    profile += bytes(-len(profile) % 4)
    profile[:4] = word(len(profile))
    return profile


def set_profile(cover, profile):
    """Replace the first nclx in the generated cover. Move its mdat and track chunks."""
    data = bytearray(cover)
    idx = data.index(b'colrnclx') - 4
    require(read(data, idx) == 19, 'cover color property size')
    delta = len(profile) + 12 - 19
    for kind in (b'meta', b'iprp', b'ipco'):
        add(data, data.index(kind)-4, delta)
    offset = data.index(b'iloc') + 16
    require(read(data, offset) == data.index(b'mdat') + 4, 'unexpected cover layout')
    add(data, offset, delta)
    shift_chunks(data, delta)
    data[idx:idx+19] = word(len(profile)+12) + b'colrprof' + profile
    return data


def extra_tasks(args, temp):
    tasks = []
    paths = {}

    def add_case(name, path, expected_frames, *, movie=True, error=None, ids=None,
                 transparent=False, **opts):
        file = path.name
        paths[file] = path
        options = dict(maxMemoryBytes=64*MIB, maxOutputBytes=16384, colorSpace='source')
        options.update(opts)
        task = dict(name=name, file=file, options=options, movie=movie, error=error, ids=ids,
                    transparent=transparent, frames=expected_frames)
        tasks.append(task)
        return task

    for depth in (8, 10):
        path = temp / f'alpha{depth}.heic'
        run(args.writer, 'write', 'heic', path, depth, 1, 6, 1, 75, 2, 0, data=frames(depth, 1))
        frames_ref = track_frames(args.movie_reference, path, 1)
        add_case(path.stem, path, frames_ref, ids=[1], transparent=True)
        add_case(path.stem+'-reuse', path, frames_ref, ids=[1], transparent=True,
                 reuseOutput=True, maxFrames=9, maxTotalOutputBytes=9*16384, colorSpace='srgb')

    alpha8 = (temp/'alpha8.heic').read_bytes()
    alpha10 = (temp/'alpha10.heic').read_bytes()
    pair = temp/'combined.heic'
    pair.write_bytes(combine(alpha8, alpha10))
    for track in (1, 3):
        frames_ref = track_frames(args.movie_reference, pair, track)
        require(frames_ref == tasks[track-1]['frames'], 'merged track differs from source')
        add_case('track-'+str(track), pair, frames_ref, ids=[1, 3], trackId=track, transparent=True)
    for name, error, opts in (
            ('ambiguous', 'unsupported-container', {}),
            ('auxiliary', 'invalid', dict(trackId=2)),
            ('unknown', 'invalid', dict(trackId=5)),
            ('frame-limit', 'limit', dict(trackId=3, maxFrames=8)),
            ('byte-limit', 'limit', dict(trackId=3, maxTotalOutputBytes=9*16384-1)),
            ('surface-limit', 'limit', dict(trackId=1, maxOutputBytes=16383))):
        add_case(name, pair, [], ids=[1, 3], error=error, **opts)

    path = temp/'prem.heic'
    path.write_bytes(prem(bytearray(alpha8)))
    add_case('prem', path, track_frames(args.movie_reference, path, 1, True),
             ids=[1], transparent=True)
    path = temp/'depth.heic'
    path.write_bytes(alpha8.replace(b'auxiliary:alpha', b'auxiliary:depth'))
    add_case('depth', path, track_frames(args.movie_reference, path, 1), ids=[1])

    for bits, lab in product((8, 16), (False, True)):
        path = temp / f"lut{bits}-{'lab' if lab else 'xyz'}.heic"
        profile = lut_profile(bits, lab)
        path.write_bytes(set_profile((args.fixtures/'vfr8.heic').read_bytes(), profile))
        w, h, raw = reference(args.reference, path)
        managed = managed_icc(path, w, h, raw)
        ref = temp / (path.stem+'.rgba')
        ref.write_bytes(managed)
        paths[ref.name] = ref
        task = add_case(path.stem, path, [expected(w,h,managed)], movie=False, colorSpace='srgb', maxOutputBytes=w*h*4)
        task['reference'] = ref.name
    return tasks, paths


def record(runtime, version, tasks, results, details, usage):
    for task, result in zip(tasks, results, strict=True):
        name, opts = task['name'], task['options']
        status, output = result['status'], result['frames']
        require(status.get('error') == task['error'] and
                status.get('frames', 0) == len(output) == len(task['frames']),
                f'{runtime} {name} failed: {status}')
        reuse = opts.get('reuseOutput', False)
        if task['movie'] and output:
            require(status['buffers'] == (1 if reuse else len(output)), 'unexpected JS allocation')
        first = status.get('firstMs')
        require((first is None) == (not output), 'unexpected first frame delivery')
        usage.append([runtime, version, name, task['trial'], status.get('error', 'decoded'),
                      len(output), opts['maxMemoryBytes'], opts['maxOutputBytes'],
                      opts.get('maxFrames', ''), opts.get('maxTotalOutputBytes', ''),
                      int(reuse), status.get('buffers', len(output)),
                      max((f['memoryBytes'] for f in output), default=''),
                      max((4*f['width']*f['height'] for f in output), default=''),
                      '' if first is None else f'{first:.3f}'])
        if task['trial'] == 1:
            for i, frame in enumerate(output):
                details.append([runtime, version, name, opts['colorSpace'], opts.get('trackId', ''),
                                i, frame['width'], frame['height'], frame['timestamp'],
                                frame['duration'], frame['memoryBytes'], frame['sha'],
                                task['frames'][i]['sha'], frame['changed'], frame['max']])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/webcodecs')
    parser.add_argument('--reference', type=Path, default=WORK / 'bin/reference')
    parser.add_argument('--movie-reference', type=Path)
    parser.add_argument('--writer', type=Path, default=ROOT / 'target/sequence-interop/rust')
    parser.add_argument('--fixtures', type=Path)
    parser.add_argument('--data', type=Path, default=WORK / 'data')
    parser.add_argument('--chromium', default=os.getenv('CHROMIUM'))
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    args.fixtures = args.fixtures or args.work / 'fixtures'
    args.movie_reference = args.movie_reference or args.work / 'web_animation'
    details, usage = [], []
    with tempfile.TemporaryDirectory(dir=args.work) as directory:
        tasks, paths = prepare_tasks(args, Path(directory))
        more, paths2 = extra_tasks(args, Path(directory))
        tasks.extend(more)
        paths.update(paths2)
        public = next(t for t in tasks if t['name'] == 'sequence24-source')
        tasks.append(dict(public, name='sequence24-reuse',
                          options=dict(public['options'], reuseOutput=True)))
        # Repeat two animations, both with transferable and reusable buffers.
        repeated = [t for t in tasks if t['name'] in ('sequence24-source', 'sequence24-reuse',
                                                       'alpha10', 'alpha10-reuse')]
        trials = [dict(t, measureUsage=True, trial=i)
                  for i in range(1, 4) for t in (tasks if i == 1 else repeated)]
        baseline = None
        for name, version, results in runtimes(args, trials, paths):
            record(name, version, trials, results, details, usage)
            pixels = [r['frames'] for r in results]
            if baseline is None:
                baseline = pixels
            require(pixels == baseline, f'{name} differs from Node.js')
            print(name, len(results), 'cases', sum(map(len, pixels)), 'frames', flush=True)
    save(args.work, 'web-tracks', 'runtime version case color requested_track frame width height '
         'timestamp_us duration_us linear_bytes sha256 reference_sha256 changed_bytes max_error',
         details, False)
    save(args.work, 'web-usage', 'runtime version case trial status frames memory_cap output_cap '
         'frame_cap total_cap reuse buffers linear_bytes rgba_bytes first_ms', usage, False)
    if args.check:
        for file in ('web-tracks.csv', 'web-usage.csv'):
            def stable_rows(root):
                with (root / file).open(encoding='utf-8', newline='') as stream:
                    return [{k:v for k,v in r.items() if k not in ('first_ms', 'version')}
                            for r in csv.DictReader(stream)]
            require(stable_rows(args.work) == stable_rows(ROOT/'docs/p17'), file+' changed')


if __name__ == '__main__':
    main()
