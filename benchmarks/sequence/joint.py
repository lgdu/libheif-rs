#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify multiplexed player exports. Read real demuxer/decoder output, not track flags."""
import argparse
import base64
import csv
from fractions import Fraction as F
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright
from interop import ROOT, require, run
from players import HERE, compare, execute, ffmpeg
from legacy import CANVAS

CASES = {'avif': ('audio', 'official-depth', 'alpha', 'prem', 'depth', 'joint', 'reorder'),
         'heic': ('alpha', 'prem', 'depth', 'joint', 'b', 'v0', 'vfr', 'loop', 'cut')}
FIELDS = ('codec case handler frames extra edits reordered alpha depth calibration audio_packets '
          'packet_copy rust_planes rust_rgba libheif_color libheif_alpha libheif_depth libheif_audio '
          'ffmpeg_color ffmpeg_alpha ffmpeg_depth ffmpeg_audio ffmpeg_default_alpha gst_video gst_audio chromium_canvas')
PREVIEW = 'codec case frames alpha depth premultiplied ffmpeg_mov gst_mov ffmpeg_apng chromium_apng'


def digest(data):
    return sha256(data).hexdigest()


def official(folder, tag):
    path = 'tests/data/colors-animated-8bpc-'+tag+'.avif'
    file = folder/'libavif'/path
    manifest = json.loads((ROOT/'benchmarks/avif-gain/official.json').read_text())
    require(digest(file.read_bytes()) == manifest['libavif']['samples'][path], path)
    return file


def packet_map(file):
    fields = ('packet=stream_index,pts,dts,duration,size,flags,data_hash:'
              'stream=id,index,codec_name,time_base,nb_frames,extradata_hash')
    probe = json.loads(execute('ffprobe', '-loglevel', 'error', '-ignore_editlist', 1,
                               '-show_entries', fields, '-show_data_hash', 'sha256',
                               '-of', 'json', file))
    result = {}
    for s in probe['streams']:
        if int(s.get('nb_frames', 0)) <= 1:
            continue
        rows = [p for p in probe['packets'] if p['stream_index'] == s['index']]
        require(len(rows) == int(s['nb_frames']), 'packet count')
        result[int(s['id'], 0)] = (s, rows)
    return result


def native(work, path, threads, rgba=False):
    mode = 'joint-rgba' if rgba else 'joint-read'
    data = io.BytesIO(run(work/'rust', mode, path.suffix[1:], path, threads).stdout)
    w, h, scale, a, z, prem, cal = map(int, data.readline().split())
    rows = []
    while line := data.readline():
        pts, dt = map(int, line.split())
        size = w*h
        sizes = [4*size] if rgba else [size*3//2]+[size]*(a+z)
        parts = [data.read(n) for n in sizes]
        require(list(map(len, parts)) == sizes, 'truncated native frame')
        rows.append((parts, F(pts, scale), F(dt, scale)))
    require(rows, 'empty output')
    return (w, h, a, z, prem, cal), rows


def planes(rows, i):
    return [(digest(p[i]), t, d) for p, t, d in rows]


def default_coverage(file, rgba):
    # Request RGBA without a map or an alpha filter. Separate decoding of
    # the auxiliary stream says nothing about what a normal player displays.
    buf = execute('ffmpeg', '-v', 'error', '-xerror', '-threads', 1, '-i', file,
                  '-an', '-threads:v', 1, '-fps_mode', 'passthrough', '-pix_fmt', 'rgba',
                  '-f', 'rawvideo', '-')
    expected = b''.join(p[0][3::4] for p, _, _ in rgba)
    if len(buf) != len(expected)*4:
        return 'count'
    actual = buf[3::4]
    if actual == expected:
        return 'exact'
    return 'opaque' if actual.count(255) == len(actual) else 'pixels/order'


def audio_frames(file):
    return execute('ffmpeg', '-v', 'error', '-xerror', '-threads', 1, '-i', file,
                   '-map', '0:a:0', '-f', 's16le', '-')


def gst(file, kind):
    env = dict(os.environ, LC_ALL='C', GST_DEBUG='qtdemux:2', GST_DEBUG_NO_COLOR='1')
    env.pop('LD_LIBRARY_PATH', None)
    env.pop('GST_DEBUG_FILE', None)
    proc = subprocess.run(['/usr/bin/python3', HERE/'gst_joint.py', file, kind],
                          capture_output=True, env=env, timeout=40)
    if proc.returncode and b'Missing decoder: meta/x-gst-fourcc-urim' in proc.stderr:
        return 'urim-only', []
    require(proc.returncode == 0, f'playbin {proc.stderr[-600:]}')
    end, rows = json.loads(proc.stdout)
    if end == 'timeout' and not rows and b'no known streams found' in proc.stderr:
        end = 'no-stream'
    require(end != 'timeout', 'GStreamer timeout')
    return end, rows


def video(file, size, expected, fmt):
    end, rows = gst(file, 'video')
    if end == 'eos' and not rows:
        return 'no-video'
    actual = []
    for layout, value, t, d, w, h in rows:
        require((w, h) == size, 'playbin dimensions')
        if layout != fmt:
            return layout
        actual.append((value, F(t, 10**9), F(d, 10**9)))
    return compare(actual, expected, '' if end == 'eos' else end, F(1, 10**9))[0]


def canvas(page, file, size, masks):
    mime = {'.heic': 'image/heic', '.avif': 'image/avif', '.apng': 'image/png'}[file.suffix]
    if not page.evaluate('(t) => ImageDecoder.isTypeSupported(t)', mime):
        return 'unsupported'
    code = CANVAS.replace('image/avif', mime)
    data = page.evaluate(code, base64.b64encode(file.read_bytes()).decode())
    actual = [(v if (w, h) == size else 'size', F(t, 10**6), F(d, 10**6))
              for w, h, t, d, v in data]
    return compare(actual, masks, tolerance=F(1, 10**6))[0]


def reference(work, file, track, size, expected, alpha=None, mono=False):
    cmd = [work/'reference', 'player-mono' if mono else 'player-read', file.suffix[1:],
           file, 8, int(alpha is not None), track, 1]
    r = subprocess.run(list(map(str, cmd)), capture_output=True, timeout=30)
    if r.returncode == 1 and b'missing decoded Alpha' in r.stderr and alpha:
        return reference(work, file, track, size, expected)[0], 'missing'
    if r.returncode == 1 and b'Did not decode all frames' in r.stderr:
        return 'incomplete', 'incomplete' if alpha else '-'
    require(r.returncode == 0, f'libheif {file.name} {r.stderr[-200:]}')
    buf = io.BytesIO(r.stdout)
    w, h, _, hz, _ = map(int, buf.readline().split())
    require((w, h) == size, 'libheif dimensions')
    color, masks = [], []
    while raw := buf.read(4):
        dt = F(struct.unpack('<I', raw)[0], hz)
        color.append((digest(buf.read(w*h if mono else w*h*3//2)), None, dt))
        if alpha:
            masks.append((digest(buf.read(w*h)), None, dt))
    return compare(color, expected)[0], compare(masks, alpha)[0] if alpha else '-'


def reference_audio(work, file):
    data = io.BytesIO(run(work/'reference', 'tracks-read', file.suffix[1:], file, 8).stdout)
    data.readline()
    handlers = []
    while line := data.readline():
        fields = line.split()
        if fields[0] == b't':
            handlers.append(int(fields[2]).to_bytes(4, 'big'))
        if fields[0] == b's':
            data.read(int(fields[-1]))
    return 'listed' if b'soun' in handlers else 'not-listed'


def check_packets(before, after, case, audio):
    require(before.keys() == after.keys(), 'lost stream')
    reordered = []
    n = 0
    for key, (s, packets) in after.items():
        src, earlier = before[key]
        require(s['codec_name'] == src['codec_name'] and s.get('extradata_hash') ==
                src.get('extradata_hash'), 'decoder configuration')
        if s['codec_name'] == 'aac':
            n = len(packets)
            require(s['time_base'] == '1/48000' and n == 8, 'AAC timing')
            for group in (earlier, packets):
                require([{k: v for k, v in p.items() if k != 'stream_index'} for p in group] ==
                        [{k: v for k, v in p.items() if k != 'stream_index'} for p in audio],
                        'audio access units or timestamps changed')
            continue
        if case == 'reorder':
            earlier = sorted(earlier, key=lambda p: p['pts'])
            require(all('K' in p['flags'] for p in earlier), 'dependent AV1 frame')
            require([p['pts'] for p in packets] == sorted(p['pts'] for p in packets),
                    'AV1 presentation not normalized')
        original = [p['data_hash'] for p in earlier]
        if case == 'cut':
            original = original[:5]
        copies = 2 if case in ('reorder', 'loop', 'cut', 'official-depth') else 1
        require([p['data_hash'] for p in packets] == original*copies, 'compressed packets')
        pts = [p['pts'] for p in packets]
        if sorted(pts) != pts:
            reordered.append(str(key))
    return '+'.join(reordered) or '-', n


def preview(args, page, folder, file, case, codec, info, rgba, masks):
    w, h, a, z, prem, _ = info
    expected = planes(rgba, 0)
    values = []
    for ext in ('mov', 'apng'):
        output = folder/('preview.'+ext)
        run(args.preview, file, output, 1, '--visual-only')
        decoded = ffmpeg(output, 0)
        status = compare(decoded, expected)[0]
        if ext == 'apng' and status == 'pixels/order':
            require([x[1:] for x in decoded] == [x[1:] for x in expected], 'APNG timing')
            # Delta rectangles may omit changes to RGB under fully transparent pixels.
            # Check every byte that can affect the displayed composite separately.
            raw = execute('ffmpeg', '-v', 'error', '-threads', 1, '-i', output, '-threads:v', 1,
                          '-fps_mode', 'passthrough', '-pix_fmt', 'rgba', '-f', 'rawvideo', '-')
            size = w*h*4
            require(len(raw) == len(rgba)*size, 'APNG output size')
            for j, ([source], _, _) in enumerate(rgba):
                actual = raw[j*size:(j+1)*size]
                require(actual[3::4] == source[3::4], 'APNG coverage')
                if actual != source:
                    require(all(not mask or source[i*4:i*4+3] == actual[i*4:i*4+3]
                                for i, mask in enumerate(source[3::4])), 'APNG visible RGB')
            status = 'hidden-rgb'
        values.append(status)
        if ext == 'mov':
            values.append(video(output, (w, h), expected, 'RGBA'))
        else:
            values.append(canvas(page, output, (w, h), masks))
    return [codec, case, len(rgba), a, z, prem, *values]


def check(args, page, folder, file, case, handler, audio, previews):
    codec = file.suffix[1:]
    target = folder/(handler+file.suffix)
    work = args.work
    result = run(work/'rust', 'export', codec, file, handler, 2, str(case == 'cut').lower(), target)
    plays, frames, extra, edits, payload = map(int, result.stdout.split())
    require(plays == (2 if case in ('loop', 'cut', 'reorder', 'official-depth') else 1), 'plays')
    require(payload == int.from_bytes(target.read_bytes()[28:32], 'big')-8, 'mdat accounting')
    after = packet_map(target)
    reordered, count = check_packets(packet_map(file), after, case, audio[0])
    info, rows = native(work, file, 1)
    w, h, a, z, prem, cal = info
    require(frames == len(rows) and not (case == 'depth' and a), 'frames or role')
    for threads in (1, 4):
        require((info, rows) == native(work, target, threads), 'planes / timing / roles')
    _, rgba = native(work, target, 4, True)
    require(len(rgba) == len(rows), 'RGBA count')
    for (parts, t, d), ([pixels], pts, dt) in zip(rows, rgba):
        require((t, d) == (pts, dt), 'RGBA timing')
        mask = parts[1] if a else bytes([255])*(w*h)
        require(mask == pixels[3::4], 'coverage or depth confusion')
        if w == 64:
            y = parts[0][:w*h]
            if prem:
                y = bytes(min(255, (v*255+m//2)//m) if m else 0 for v, m in zip(y, mask))
            require(y == pixels[0::4] == pixels[1::4] == pixels[2::4], 'straight RGB')
    masks = [(digest(p[0][3::4]), t, dt) for p, t, dt in rgba]
    size = (w, h)
    color = planes(rows, 0)
    rc, ra = reference(work, target, 1, size, color, masks if a else None)
    rz = reference(work, target, 2+a, size, planes(rows, 1+a), mono=True)[0] if z else '-'
    rs = reference_audio(work, target) if count else '-'
    ff = [compare(ffmpeg(target, after[i+1][0]['index']), planes(rows, i))[0]
          for i in range(1+a+z)]
    if not a:
        ff.insert(1, '-')
    if not z:
        ff.append('-')
    if count:
        require(audio_frames(target) == audio[1], 'FFmpeg decoded audio')
        require(gst(target, 'audio') == audio[2], 'playbin decoded audio')
    sound = 'exact' if count else '-'
    default = default_coverage(target, rgba)
    gv = video(target, size, color, 'I420')
    browser = canvas(page, target, size, masks)
    row = [codec, case, handler, frames, extra, edits, reordered, a, z, int(cal), count,
           'exact', 'exact', 'exact', rc, ra, rz, rs, *ff, sound, default, gv, sound, browser]
    print(*row, flush=True)
    if handler == 'pict' and case in ('alpha', 'prem', 'depth', 'joint', 'b', 'reorder'):
        p = preview(args, page, folder, target, case, codec, info, rgba, masks)
        print('preview', *p, flush=True)
        previews.append(p)
    return row


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True, help='verified AVIF official sample root')
    ap.add_argument('--preview', type=Path, default=ROOT/'target/release/examples/alpha_playback')
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    src = official(args.data, 'audio')
    sound = packet_map(src)[2][1], audio_frames(src), gst(src, 'audio')
    require(sound[1] and sound[2][0] == 'eos' and sound[2][1], 'no audio reference')
    rows, previews = [], []
    with sync_playwright() as pw:
        b = pw.chromium.launch(executable_path=args.chromium, headless=True)
        page = b.new_page(offline=True)
        page.route('https://test.invalid/**', lambda route: route.fulfill(
            status=200, content_type='text/html', body='<!doctype html><meta charset=utf-8>'))
        page.goto('https://test.invalid/')
        for codec, cases in CASES.items():
            for case in cases:
                with TemporaryDirectory(dir=args.work) as tmp:
                    folder = Path(tmp)
                    file = folder/('source.'+codec)
                    if case in ('audio', 'official-depth'):
                        file.write_bytes((src if case == 'audio' else official(args.data, 'depth-exif-xmp')).read_bytes())
                    else:
                        run(args.work/'rust', 'joint-write', codec, file, case, src)
                    for handler in ('vide', 'pict'):
                        print('checking', codec, case, handler, flush=True)
                        rows.append(check(args, page, folder, file, case, handler, sound, previews))
        b.close()
    for name, header, data in [('sequence-joint', FIELDS, rows), ('sequence-preview', PREVIEW, previews)]:
        buf = io.StringIO()
        writer = csv.writer(buf, lineterminator='\n')
        writer.writerow(header.split())
        writer.writerows(data)
        result = buf.getvalue().encode()
        (args.work/(name+'.csv')).write_bytes(result)
        if args.check:
            require(result == (ROOT/'docs'/(name+'.csv')).read_bytes(), name+' changed')


if __name__ == '__main__':
    main()
