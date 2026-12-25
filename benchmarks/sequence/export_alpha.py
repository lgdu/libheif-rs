#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Explicit Alpha paths, separate from a player's default stream selection."""
import argparse
import csv
from fractions import Fraction as F
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from export import CASES, prepare
from interop import ROOT, require, run
from players import HERE, compare, execute, expected, get, selected, split

BASELINE = ROOT/'docs/sequence-export-alpha.csv'


def gstreamer(work, target):
    # Playback adapter: Rust handles track association, edits and decoding.
    # The two explicit pads must negotiate the actual range of these fixtures.
    codec = target.suffix[1:]
    ranges = execute('ffprobe', '-v', 'error', '-of', 'csv=p=0', '-show_entries',
                     'stream=color_range', target).decode().splitlines()
    require(len(ranges) == 2 and ranges[0] == ranges[1] and ranges[0] in ('pc', 'tv'),
            'expected matched color and Alpha ranges')
    data = run(work/'rust', 'player-read', codec, target, 1, 1, 1).stdout
    env = dict(os.environ)
    env.pop('LD_LIBRARY_PATH', None)
    result = subprocess.run(['/usr/bin/python3', HERE/'gst_alpha.py', ranges[0]],
                            input=data, capture_output=True, timeout=45, env=env)
    require(result.returncode == 0, f'alphacombine: {result.stderr[-300:]}')
    return [((yuv, alpha), F(pts, 10**9), F(dt, 10**9))
            for yuv, alpha, pts, dt in json.loads(result.stdout)]


def ffmpeg(target, size):
    # Explicitly bind stream 1 as Alpha. Only use the two known typed outputs.
    data = execute('ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-copyts', '-threads', 1,
                   '-i', target, '-filter_complex_threads', 1, '-filter_complex',
                   '[0:v:0][0:v:1]alphamerge[a]', '-map', '[a]', '-fps_mode', 'passthrough',
                   '-threads:v', 1, '-pix_fmt', 'yuva420p', '-f', 'rawvideo', '-')
    pixels = size[0]*size[1]
    n = pixels*5//2
    return [(sha256(b[:-pixels]).hexdigest(), sha256(b[-pixels:]).hexdigest())
            for b in split(data, n, len(data)//n)]


def suite(work, path, row, folder):
    source, _, _, planes, _ = next(selected(path, row['layout']))
    _, delta, scale, size, _ = source[1]
    codec = path.suffix[1:]
    for name in ('loop', 'start-loop', 'lossless-start', 'combined'):
        case = name.removeprefix('lossless-')
        plays, cuts = CASES[case]
        src = prepare(work, path, folder, case, plays, cuts, delta)
        truth, _ = expected(planes, delta*scale, plays, cuts)
        for handler in ('pict', 'vide'):
            target = folder/('alpha'+path.suffix)
            if name == case:
                run(work/'rust', 'export', codec, src, handler, 'all', 'true', target)
            else:
                run(work/'rust', 'export-lossless', codec, src, handler, plays, 'false', target)
            merged = ffmpeg(target, size)
            status = 'count' if len(merged) != len(truth) else (
                'exact' if merged == [frame[0] for frame in truth] else 'pixels/order')
            frames = gstreamer(work, target)
            gst = compare(frames, truth, tolerance=F(1, 10**9))[0]
            require(gst == 'exact', 'GStreamer A420 mismatch')
            result = [path.name, name, handler, len(truth), status, len(merged), gst, len(frames)]
            print(*result, flush=True)
            yield result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True)
    ap.add_argument('--fetch', action='store_true')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    args.data.mkdir(parents=True, exist_ok=True)
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow('source case handler frames ffmpeg_yuva420p ffmpeg_frames '
                   'rust_gst_a420 gst_frames'.split())
    with TemporaryDirectory(dir=args.work) as tmp, (HERE/'player-samples.csv').open() as f:
        for row in csv.DictReader(f):
            if row['file'] in ('anim.heic', 'alpha_video.avif'):
                path = get(row, args.data, args.fetch)
                table.writerows(suite(args.work, path, row, Path(tmp)))
    data = output.getvalue().encode()
    (args.work/BASELINE.name).write_bytes(data)
    if args.check:
        require(data == BASELINE.read_bytes(), 'composite playback changed')


if __name__ == '__main__':
    main()
