#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare physically expanded exports against original packets and source pixels."""
import argparse
import csv
from fractions import Fraction as F
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from playwright.sync_api import sync_playwright

from interop import ROOT, require, run
from legacy import canvas_frames
from players import (HERE, PLANS, compare, execute, expected, ffmpeg, get, playbin, probe,
                     reference, rust, selected)

BASELINE = ROOT/'docs/sequence-export.csv'
# Source ticks are converted from frame counts below. The two source pairs
# have one shared key at zero. The repeat fixture has a second one at six.
CASES = {
    'once': (1, [(6, 0)]),
    'loop': PLANS['loop'],
    'start': PLANS['start'],
    'start-loop': (2, [(6, 3)]),
    'leading': PLANS['leading'],
    'middle': PLANS['middle'],
    'combined': PLANS['combined'],
    'restart': (2, [(3, 6)]),
    'false-sync': (2, [(3, 3)]),
    'unshared': (2, [(3, 6)]),
}
ORIGINALS = {
    'star-animated-8bpc-1-repetition.avif': ('finite', 2),
    'star-animated-8bpc-10-repetition.avif': ('finite', 11),
    'star-animated-8bpc-infinite-repetition.avif': ('capped', 3),
    'colors-animated-8bpc-alpha-exif-xmp.avif': ('capped', 2),
    'star-animated-8bpc-with-alpha.avif': ('legacy', 1),
}


def schedule(case, plays, cuts, count):
    """Independent source sample numbers for stored packets and displayed frames."""
    packets, visible, keys = [], [], []
    for _ in range(plays):
        end = None
        for n, start in cuts or [(count, 0)]:
            if start < 0:
                continue
            if start != end:
                sync = 6 if case == 'restart' else 0
                keys.append(len(packets))
                packets.extend(range(sync, start))
            visible.extend(range(len(packets), len(packets)+n))
            packets.extend(range(start, start+n))
            end = start+n
    return packets, visible, keys


def prepare(work, src, folder, case, plays, cuts, dt):
    codec = src.suffix[1:]
    dst = folder/('input'+src.suffix)
    if case in ('restart', 'false-sync', 'unshared'):
        base = folder/('repeat'+src.suffix)
        run(work/'rust', 'player-fixture', codec, src, 1, 'pict', base, data=b'0')
        src = base
    plan = [plays]
    for n, start in cuts:
        plan.extend((dt*n, -1 if start < 0 else dt*start))
    run(work/'rust', 'player-fixture', codec, src, 1, 'pict', dst,
        data=' '.join(map(str, plan)).encode())
    if case in ('false-sync', 'unshared'):
        # Only change the second stss entry, leaving both coded streams intact.
        data = dst.read_bytes()
        marker = b'stss'+b'\0'*7+b'\x02\0\0\0\x01\0\0\0\x07'
        require(data.count(marker) == 2, 'unexpected sync table')
        if case == 'false-sync':
            data = data.replace(marker, marker[:-1]+b'\x04')
        else:
            a, b = data.rsplit(marker, 1)
            data = a+marker[:-1]+b'\x04'+b
        dst.write_bytes(data)
    return dst


def check_sync(path, count, keys, alpha_keys):
    data = path.read_bytes()
    expected_tables = [keys] + ([alpha_keys] if alpha_keys is not None else [])
    for key in expected_tables:
        marker = b'stss'+bytes(4)+len(key).to_bytes(4, 'big')+b''.join(
            (n+1).to_bytes(4, 'big') for n in key)
        if len(key) != count:
            require(marker in data, 'missing output sync points')
            data = data.replace(marker, b'', 1)


def colors(path, tracks):
    fields = ('color_range', 'color_space', 'color_transfer', 'color_primaries')
    streams = json.loads(execute('ffprobe', '-v', 'error', '-ignore_editlist', 1,
                                 '-show_entries', 'stream=index,'+','.join(fields),
                                 '-of', 'json', path))['streams']
    by_id = {s['index']: s for s in streams}
    main = by_id[tracks[1][0]]
    result = tuple(main.get(k) for k in fields)
    if 2 in tracks:
        # Monochrome Alpha can omit its primaries, but its range is significant.
        result += (by_id[tracks[2][0]].get('color_range'),)
    return result


def payload_size(path):
    with path.open('rb') as f:
        size, kind = struct.unpack('>I4s', f.read(8))
        require(kind == b'ftyp', 'missing ftyp')
        f.seek(size)
        length, kind = struct.unpack('>I4s', f.read(8))
        require(kind == b'mdat' and length > 8, 'missing player payload')
        return length-8


def check(work, page, path, row, handler, case, plan, source, planes, folder, signal, lossless=False):
    plays, cuts = plan
    codec = path.suffix[1:]
    alpha = row['layout'] != 'single'
    _, dt, clock, size, _ = source[1]
    original = case not in CASES
    src = path if original else prepare(work, path, folder, case, plays, cuts, dt)
    target = folder/('output-'+handler+path.suffix)
    stored, visible, keys = schedule(case, plays, cuts, len(planes))
    if case in ('false-sync', 'unshared', 'restart'):
        planes = planes[:6]*2
    frames, duration = expected(planes, dt*clock, plays, cuts)
    require(len(visible) == len(frames), 'schedule length')
    need_edits = len(stored) != len(visible) or any(start < 0 for _, start in cuts)
    cmd = [work/'rust', 'export', codec, src, handler]
    if need_edits or case == 'capped':
        test = subprocess.run(list(map(str, [*cmd, 'all', 'false', folder/'forbidden'])),
                              capture_output=True, timeout=20)
        require(test.returncode == 1 and b'Unsupported(' in test.stderr and
                not (folder/'forbidden').exists(), 'unsafe export without opt-in')
    cap = plays if case == 'capped' else 'all'
    transcode = [work/'rust', 'export-lossless', codec, src, handler, plays, 'false']
    if case in ('leading', 'middle', 'combined'):
        test = subprocess.run(list(map(str, [*transcode, folder/'forbidden'])),
                              capture_output=True, timeout=20)
        require(test.returncode == 1 and b'contains a gap' in test.stderr
                and not (folder/'forbidden').exists(), 'lossless export filled a gap')
    if lossless:
        run(*transcode, target)
        passes, count, hidden, edits = plays, len(frames), 0, 0
        stored = visible = keys = list(range(count))
        need_edits = False
        payload = payload_size(target)
    else:
        report = run(*cmd, cap, str(need_edits).lower(), target).stdout
        passes, count, hidden, edits, payload = map(int, report.split())
        require(payload == payload_size(target), 'compressed payload size')
    require((passes, count, hidden, bool(edits)) ==
            (plays, len(frames), len(stored)-len(visible), need_edits), 'export counters')
    tracks = probe(target)
    require(tracks.keys() == source.keys(), 'auxiliary track lost')
    coded = colors(target, tracks)
    require(coded == signal, f'changed color or Alpha range {path.name} {case} {signal} -> {coded}')
    for k, (_, delta, scale, dimensions, hashes) in tracks.items():
        require((delta*scale, dimensions) == (dt*clock, size), 'packet timing or dimensions')
        require(len(hashes) == len(stored), 'physical sample count')
        if not lossless:
            repeat = case in ('restart', 'unshared', 'false-sync')
            require(hashes == [source[k][4][i % 6 if repeat else i] for i in stored],
                    'compressed packets changed')
    # For the asymmetric fixture, only color keeps the key at six.
    more = [i for i, sample in enumerate(stored) if sample == 6] if case == 'unshared' else []
    check_sync(target, len(stored), sorted(keys+more), keys if alpha else None)
    truth = [(p, t, d, 0, sample) for (p, t, d, _, _), sample in zip(frames, visible)]
    for threads in (1, 4):
        decoded = rust(work, target, 1, threads, 1, size, alpha, len(stored),
                       duration*plays, handler, False)
        require(decoded == truth, f'Rust pixels, timing or preroll {case} {handler}')
    color = [(p[0], t, d) for p, t, d, _, _ in truth]
    aux = [(p[1], t, d) for p, t, d, _, _ in truth]
    result = [path.name, ('lossless-' if lossless else '')+case,
              handler, plays, count, hidden, edits, len(keys), payload,
              src.stat().st_size, target.stat().st_size, 'exact']
    ref, missing = reference(work, target, 1, size, alpha, 1)
    ref_result = compare([(p[0], t, d) for p, t, d in ref], color)
    mask = 'no-alpha' if not alpha else 'missing' if missing else compare(
        [(p[1], t, d) for p, t, d in ref], aux)[0]
    result.extend([ref_result[0], len(ref), mask])
    video = ffmpeg(target, tracks[1][0])
    result.extend([compare(video, color)[0], len(video)])
    if alpha:
        masks = ffmpeg(target, tracks[2][0])
        result.extend([compare(masks, aux)[0], len(masks)])
    else:
        result.extend(['no-alpha', 0])
    status, sink = playbin(target)
    rendered = [(h if (w, height) == size else 'size', F(t, 10**9), F(d, 10**9))
                for h, t, d, w, height in sink]
    result.extend([compare(rendered, color, '' if status == 'eos' else status, F(1, 10**9))[0],
                   len(rendered)])
    supported = page.evaluate('(type)=>ImageDecoder.isTypeSupported(type)', 'image/'+codec)
    if supported:
        canvas = canvas_frames(page, target)
        opaque = sha256(b'\xff'*(size[0]*size[1])).hexdigest()
        browser = [(h if (w, height) == size else 'size', F(t, 10**6), F(d, 10**6))
                   for w, height, t, d, h in canvas]
        result.extend([compare(browser, [(a or opaque, t, dt) for a, t, dt in aux],
                               tolerance=F(1, 10**6))[0], len(canvas)])
    else:
        require(codec == 'heic', 'Chromium AVIF support is required')
        result.extend(['unsupported', 0])
    print(*result, flush=True)
    return result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--data', type=Path, required=True)
    ap.add_argument('--chromium', default='/usr/bin/chromium')
    ap.add_argument('--fetch', action='store_true')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    args.data.mkdir(parents=True, exist_ok=True)
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow('source case handler plays frames preroll edits common_sync media_bytes '
                   'source_bytes output_bytes rust libheif libheif_frames libheif_alpha '
                   'ffmpeg ffmpeg_frames ffmpeg_aux ffmpeg_aux_frames playbin playbin_frames '
                   'chromium_canvas chromium_frames'.split())
    with TemporaryDirectory(dir=args.work) as tmp, sync_playwright() as pw:
        b = pw.chromium.launch(executable_path=args.chromium, headless=True)
        print('Chromium', b.version, flush=True)
        page = b.new_page(offline=True)
        page.route('https://test.invalid/**', lambda r: r.fulfill(
            status=200, content_type='text/html', body='<!doctype html><meta charset=utf-8>'))
        page.goto('https://test.invalid/')
        with (HERE/'player-samples.csv').open() as f:
            for row in csv.DictReader(f):
                name = row['file']
                if name in ORIGINALS:
                    case, n = ORIGINALS[name]
                    plans = {case: (n, [])}
                elif name in ('alpha_video.avif', 'anim.heic'):
                    plans = CASES
                else:
                    continue
                path = get(row, args.data, args.fetch)
                source, _, _, planes, _ = next(selected(path, row['layout']))
                signal = colors(path, source)
                for case, plan in plans.items():
                    for handler in ('pict', 'vide'):
                        for lossless in ([False, True] if case in ('start', 'start-loop') else [False]):
                            table.writerow(check(args.work, page, path, row, handler, case, plan,
                                                 source, planes, Path(tmp), signal, lossless))
        b.close()
    data = output.getvalue().encode()
    (args.work/BASELINE.name).write_bytes(data)
    if args.check:
        require(data == BASELINE.read_bytes(), 'player exports changed')


if __name__ == '__main__':
    main()
