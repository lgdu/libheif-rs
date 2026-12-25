#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare public originals and packet-identical HEIC/AVIF edits in two players."""
import argparse
import base64
import csv
from fractions import Fraction as F
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import re
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

from interop import ROOT, require, run

HERE = Path(__file__).resolve().parent
BASELINE = ROOT/'docs/sequence-players.csv'
# (passes including first, [(length in frames, first sample or -1 for empty)])
# Both source tracks are CFR and aligned. Cuts include non-sync samples.
PLANS = {
    'plain': (1, []),
    'start': (1, [(6, 3)]),
    'leading': (1, [(3, -1), (6, 0)]),
    'middle': (1, [(3, 0), (3, -1), (3, 3)]),
    'loop': (2, [(6, 0)]),
    'expanded': (1, []),  # 12 physical samples, no edit list
    'combined': (2, [(2, -1), (3, 2), (2, -1), (3, 8)]),
}
READERS = ('rust', 'libheif', 'ffmpeg', 'ffplay', 'playbin')


def get(row, folder, fetch):
    path = folder/row['file']
    require(path.parent == folder and path.suffix in ('.avif', '.heic'), 'bad sample path')
    size = int(row['bytes'])
    if fetch and not path.exists():
        data = subprocess.check_output(['curl', '-fsSL', '--retry', '3', '--max-time', '45',
                                        '--max-filesize', str(2*size), row['url']])
        if row['url'].endswith('?format=TEXT'):
            data = base64.b64decode(data)
        require(len(data) == size and sha256(data).hexdigest() == row['sha256'], path.name)
        path.write_bytes(data)
    require(path.stat().st_size == size and sha256(path.read_bytes()).hexdigest() == row['sha256'],
            f'wrong input {path}')
    return path


def execute(*args, env=None):
    p = subprocess.run(list(map(str, args)), capture_output=True, timeout=45, env=env)
    require(p.returncode == 0, f'{args[0]} {p.returncode} {p.stderr[-400:]}')
    return p.stdout


def probe(path):
    fields = ('packet=stream_index,pts,duration,data_hash:'
              'stream=id,index,codec_name,time_base,nb_frames,width,height')
    data = json.loads(execute('ffprobe', '-v', 'error', '-ignore_editlist', 1,
                              '-show_entries', fields, '-show_data_hash', 'sha256',
                              '-of', 'json', path))
    tracks = {}
    for s in data['streams']:
        if int(s['nb_frames']) == 1:  # independent stills can reuse a track ID
            continue
        key = int(s['id'], 0)
        require(key not in tracks, 'duplicate track')
        packets = [p for p in data['packets'] if p['stream_index'] == s['index']]
        dt = packets[0]['duration']
        require(len(packets) == int(s['nb_frames']) and dt > 0 and
                all((p['pts'], p['duration']) == (i*dt, dt) for i, p in enumerate(packets)),
                'expected a complete CFR track in presentation order')
        tracks[key] = (s['index'], dt, F(s['time_base']), (s['width'], s['height']),
                       [p['data_hash'] for p in packets])
    return tracks


def ffmpeg(path, stream, raw=False):
    # Raw media with edits disabled supplies the independent pixel oracle.
    common = ['ffmpeg', '-nostdin', '-nostats', '-v', 'error', '-xerror', '-copyts', '-threads', 1,
              *(['-ignore_editlist', int(raw)] if path.suffix != '.apng' else []),
              '-i', path, '-map', f'0:{stream}', '-fps_mode',
              'passthrough', '-threads:v', 1, '-enc_time_base', 'demux']
    if raw:
        return execute(*common, '-f', 'rawvideo', '-')
    log = execute(*common, '-f', 'framehash', '-hash', 'sha256', '-').decode()
    clock = F(re.search(r'#tb 0: (\d+/\d+)', log)[1])
    rows = []
    for line in log.splitlines():
        if not line.startswith('#'):
            _, _, pts, length, _, digest = line.split(',')
            rows.append((digest.strip(), int(pts)*clock, int(length)*clock))
    return rows


def split(data, size, count):
    require(len(data) == size*count, 'unexpected raw plane layout')
    return [data[i:i+size] for i in range(0, len(data), size)]


def expected(planes, tick, plays, cuts):
    """Use source indices and exact rational time, independent of the Rust edit parser."""
    frames = []
    current = 0
    for play in range(plays or 3):
        for n, start in cuts or [(len(planes), 0)]:
            require(n > 0 and (start == -1 or 0 <= start <= len(planes)-n), 'bad edit')
            if start >= 0:
                for i in range(n):
                    frames.append((planes[start+i], (current+i)*tick, tick, play, start+i))
            current += n
    return frames, current*tick/(plays or 3)


def ffplay(path, stream):
    # -vst selects the animation rather than an arbitrary attached still.
    env = dict(os.environ, SDL_VIDEODRIVER='dummy', SDL_RENDER_DRIVER='software')
    p = subprocess.run(['ffplay', '-v', 'info', '-nostats', '-an', '-sn', '-autoexit',
                        '-noframedrop', '-threads', '1', '-vst', str(stream), '-vf', 'showinfo',
                        '-i', path], capture_output=True, timeout=30, env=env)
    log = p.stderr.decode(errors='replace')
    clock = re.search(r'config in time_base: (\d+/\d+)', log)
    images = re.findall(r'pts:\s*(-?\d+).*?duration:\s*(\d+).*?fmt:yuvj?420p .*?checksum:([0-9A-F]{8})', log)
    require(not p.returncode and clock and images and len(images) == log.count('plane_checksum:'),
            'incomplete FFplay trace '+log[-350:])
    base = F(clock[1])
    return [(int(digest, 16), int(pts)*base, int(dt)*base) for pts, dt, digest in images]


def playbin(path):
    env = dict(os.environ, LC_ALL='C', GST_DEBUG='qtdemux:2', GST_DEBUG_NO_COLOR='1')
    env.pop('LD_LIBRARY_PATH', None)  # use the player's own plugins
    env.pop('GST_DEBUG_FILE', None)
    proc = subprocess.run(['/usr/bin/python3', HERE/'gst_player.py', path], env=env,
                          timeout=30, capture_output=True, check=True)
    end, frames = json.loads(proc.stdout)
    # playbin can consume a child demuxer's error before forwarding it to
    # the bus. Require explicit evidence even when no buffer arrived.
    if end == 'timeout' and not frames and b'no known streams found' in proc.stderr:
        end = 'no-stream'
    require(end != 'timeout', 'playbin did not reach EOS')
    return end, frames


def rust(work, path, track, threads, plays, size, alpha, count, duration, handler, legacy):
    args = [work/'rust', 'player-read', path.suffix[1:], path, track, threads, plays or 3]
    if legacy:
        p = subprocess.run(list(map(str, args)), capture_output=True, timeout=20)
        require(p.returncode == 1 and b'auxiliary track reference' in p.stderr, 'legacy layout changed')
        return []
    data = io.BytesIO(run(*args).stdout)
    *values, name = data.readline().split()
    w, h, scale, repeat, length, samples = map(int, values)
    require(((w, h), repeat, samples, F(length, scale), name.decode()) ==
            (size, plays, count, duration, handler), 'Rust track declaration')
    rows = []
    while line := data.readline():
        play, index, pts, dt, mask = map(int, line.split())
        require(mask == alpha, 'missing or unexpected Alpha')
        rows.append((read_planes(data, size, alpha), F(pts, scale), F(dt, scale), play, index))
    return rows


def read_planes(data, size, alpha):
    w, h = size
    n = w*h+2*((w+1)//2)*((h+1)//2)
    color = data.read(n)
    mask = data.read(w*h) if alpha else b''
    require(len(color) == n and len(mask) == w*h*alpha, 'truncated image')
    return sha256(color).hexdigest(), sha256(mask).hexdigest() if alpha else ''


def reference(work, path, track, size, alpha, limit):
    cmd = [work/'reference', 'player-read', path.suffix[1:], path, 8, int(alpha), track, limit]
    p = subprocess.run(list(map(str, cmd)), capture_output=True, timeout=35)
    missing = alpha and p.returncode == 1 and p.stderr.strip() == b'missing decoded Alpha'
    if missing:
        cmd[5] = 0
        alpha = False
        p = run(*cmd)
    require(not p.returncode, f'libheif process failure {p.returncode} {p.stderr[-200:]}')
    data = io.BytesIO(p.stdout)
    w, h, _, scale, _ = map(int, data.readline().split())
    require((w, h) == size, 'libheif resolution')
    rows = []
    while header := data.read(4):
        dt, = struct.unpack('<I', header)
        rows.append((read_planes(data, size, alpha), None, F(dt, scale)))
    return rows, missing


def compare(actual, target, error='', tolerance=0):
    if actual is None:
        return ['error', '', '', '']
    first = actual[0][1] if actual else None
    gap = None if first is None else sum(
        max(0, b[1]-a[1]-a[2]) for a, b in zip(actual, actual[1:]))
    if error:
        status = error
    elif len(actual) != len(target):
        status = 'count'
    elif any(x[0] != y[0] for x, y in zip(actual, target)):
        status = 'pixels/order'
    elif any(abs(x[2]-y[2]) > tolerance or (x[1] is not None and abs(x[1]-y[1]) > tolerance)
             for x, y in zip(actual, target)):
        status = 'timing'
    elif first is None and (target[0][1] or any(
            b[1] != a[1]+a[2] for a, b in zip(target, target[1:]))):
        status = 'gap-unreported'
    else:
        status = 'exact'
    return [status, len(actual), first, gap]


def selected(path, layout):
    tracks = probe(path)
    require(set(tracks) == ({1} if layout == 'single' else {1, 2}), 'track count')
    # The legacy auxiliary uses pict+auxl without auxi. Do not infer semantics
    # from its monochrome pixels. Keep the rejection visible in the report.
    alpha = layout in ('alpha', 'legacy')
    for track in ([1] if alpha else tracks):
        stream, dt, clock, (w, h), packets = tracks[track]
        count = len(packets)
        n = w*h + 2*((w+1)//2)*((h+1)//2)
        raw = split(ffmpeg(path, stream, True), n, count)
        identifiers = [sha256(frame).hexdigest() for frame in raw]
        checksums = dict(zip(identifiers, [zlib.adler32(frame, 0) for frame in raw]))
        require(len(set(checksums.values())) == len(checksums), 'ambiguous FFplay checksum')
        masks = ['']*count
        if alpha:
            require(tracks[2][1:4] == tracks[1][1:4], 'mask dimensions or timing')
            masks = [sha256(b).hexdigest() for b in
                     split(ffmpeg(path, tracks[2][0], True), w*h, count)]
        handler = 'vide' if track == 2 and layout == 'picture+video' else 'pict'
        yield tracks, track, handler, list(zip(identifiers, masks)), checksums


def check(work, path, row, case, plan, source, track, handler, planes, checksums, gst):
    plays, cuts = plan
    layout = row['layout']
    alpha, legacy = layout in ('alpha', 'legacy'), layout == 'legacy'
    tracks = source if case == 'original' else probe(path)

    def materialize(items):
        return items[:6]*2 if case == 'expanded' else items

    require(tracks.keys() == source.keys() and all(
        tracks[k][1:4] == source[k][1:4] and tracks[k][4] == materialize(source[k][4])
        for k in tracks), 'compressed packets or timing changed')
    planes = materialize(planes)
    stream, dt, clock, size, packets = tracks[track]
    frames, duration = expected(planes, dt*clock, plays, cuts)
    report = [row['file'], layout, track, handler, case, plays or 'infinite', len(packets),
              len(frames), frames[0][1], duration, sum(n for n, start in cuts if start < 0)*dt*clock, path.stat().st_size]
    for threads in (1, 4):
        actual = rust(work, path, track, threads, plays, size, alpha, len(packets),
                      duration, handler, legacy)
        if not legacy:
            require(actual == frames, f'Rust mismatch {row["file"]} {case} {track} {threads}')
    report.extend(compare(actual, frames, 'reject-auxl' if legacy else ''))
    orig, missing = reference(work, path, track, size, alpha, len(frames))
    colors = [(pixels[0], t, length) for pixels, t, length, _, _ in frames]
    if missing:
        color_result = compare([(p[0], t, d) for p, t, d in orig], colors)
        color_result[0] = 'color-only/'+color_result[0]
        report.extend(color_result)
    else:
        report.extend(compare(orig, frames))
    decoded = ffmpeg(path, stream)
    if alpha:
        mask = ffmpeg(path, tracks[2][0])
        require([x[1:] for x in mask] == [x[1:] for x in decoded], 'FFmpeg Alpha sync')
        decoded = [((p, a[0]), t, length) for (p, t, length), a in zip(decoded, mask)]
        report.extend(compare(decoded, frames))
    else:
        report.extend(compare(decoded, colors))
    report.extend(compare(ffplay(path, stream), [(checksums[p], t, d) for p, t, d in colors]))
    end, sink = gst
    video = [(digest if (w, h) == size else 'wrong-size', F(t, 10**9), F(d, 10**9))
             for digest, t, d, w, h in sink]
    # One auto-selection per file. C031 has identical pictures on pict and
    # vide. Compare its single playbin run with the video track only.
    if track == (2 if layout == 'picture+video' else 1):
        report.extend(compare(video, colors, '' if end == 'eos' else end, F(1, 10**9)))
    else:
        report.extend(['']*4)
    print(*report, flush=True)
    return report


def suite(work, path, row, folder):
    gst = playbin(path)
    for source, track, handler, planes, checksums in selected(path, row['layout']):
        plan = (int(row['plays']), [])
        yield check(work, path, row, 'original', plan, source, track, handler, planes, checksums, gst)
        if path.name not in ('anim.heic', 'alpha_video.avif'):
            continue
        dt = source[track][1]
        for case, plan in PLANS.items():
            plays, cuts = plan
            numbers = [0 if case == 'expanded' else plays]
            for n, start in cuts:
                numbers.extend([dt*n, -1 if start < 0 else dt*start])
            for mode in ('pict', 'vide'):
                dest = folder/f'{case}-{mode}{path.suffix}'
                run(work/'rust', 'player-write', path.suffix[1:], path, track, mode, dest,
                    data=' '.join(map(str, numbers)).encode())
                yield check(work, dest, row, case, plan, source, track, mode, planes,
                            checksums, playbin(dest))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True)
    ap.add_argument('--fetch', action='store_true')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    args.data.mkdir(parents=True, exist_ok=True)
    result = io.StringIO()
    table = csv.writer(result, lineterminator='\n')
    table.writerow('source layout track handler case plays samples frames first_pts pass_seconds empty_seconds bytes'.split()
                   + [name+suffix for name in READERS for suffix in ('', '_frames', '_first', '_inner_gaps')])
    with (HERE/'player-samples.csv').open() as f, TemporaryDirectory(dir=args.work) as tmp:
        for row in csv.DictReader(f):
            path = get(row, args.data, args.fetch)
            print(path.name, flush=True)
            table.writerows(suite(args.work, path, row, Path(tmp)))
    data = result.getvalue().encode()
    (args.work/BASELINE.name).write_bytes(data)
    if args.check:
        require(data == BASELINE.read_bytes(), 'player results changed')


if __name__ == '__main__':
    main()
