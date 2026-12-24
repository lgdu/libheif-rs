#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check HEVC composition order, decode-only preroll, edits and every seek suffix."""
import argparse
import csv
from dataclasses import dataclass
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from corpus import ROOT, WORK, download, require, verify
from replay import invoke
from seek import ffmpeg, numbers, source
from seek_aux import MATRIX, N, box, encode_stream, visual, words

BASELINE = ROOT/'docs/heic-reorder.csv'
C041 = dict(source='conformance', path='C041.heic', bytes=52191,
            sha256='7a90757b22d3448267f44cc163e19611961e1228cd67a614b6ac8c4144bf082d')


def alpha_sample(data, fetch):
    path = data/'gen2brain'/'anim.heic'
    url = ('https://raw.githubusercontent.com/gen2brain/heic/'
           '282fe85b769a038f9cbebfe9311abf90f782fa06/testdata/anim.heic')
    digest = '10784e568546d6aee7e88e5db141af873ae2cb6baffb0993d29743191dba369a'
    if fetch:
        download(url, path, 12895, digest)
    verify(path, 12895, digest)
    return path


@dataclass
class Stream:
    config: bytes
    units: list
    frames: list
    order: list  # physical -> display index, obtained from the encoder's MP4
    sync: list


def encode(root, track, bframes, cra=False, radl=False):
    fmt = 'yuv420p' if track == 1 else 'gray'
    # Distinct per-track patterns catch a misbound plane even at equal PTS.
    frames = []
    for i in range(N):
        y = (16+16*i, 255*i//(N-1), 235-16*i)[track-1]
        uv = bytes([80+i])*64+bytes([160-i])*64 if track == 1 else b''
        frames.append(bytes([y])*256+uv)
    params = (f'lossless=1:bframes={bframes}:b-adapt=0:b-pyramid=1:open-gop={int(cra)}:'
              f'radl={3 if radl else 0}:keyint=8:min-keyint=8:scenecut=0:repeat-headers=0:info=0:'
              'pools=none:frame-threads=1:log-level=error')
    config, units, packets = encode_stream(root, track, fmt, frames, params)
    pts = [p['pts'] for p in packets]
    order = [sorted(pts).index(t) for t in pts]
    sync = [i for i, p in enumerate(packets) if 'K' in p['flags']]
    require(sorted(order) == list(range(N)) and [order[i] for i in sync] == [0, 8],
            'unexpected encoder timing')
    kinds = [p[4] >> 1 for p in units]
    if cra:
        require(kinds[sync[1]] == 21 and set(kinds) >= {8, 9}, 'missing CRA or RASL')
    if radl:
        require(kinds[sync[1]] == 19 and set(kinds) >= {6, 7}, 'missing IDR or RADL')
    require(ffmpeg(root/f'{track}.mp4', 0, fmt) == b''.join(frames), 'lossless encode')
    return Stream(config, units, frames, order, sync)


def fixture(root, name, streams, version, ticks, edits):
    # Movie scale 1200, track scales 1200/2400/600. v0 has an unsigned
    # lead that elst removes. v1 has signed offsets including negative ones.
    lead = 300 if version == 0 else 0
    length = sum(length for _, length in edits)
    ftyp = box(b'ftyp', b'msf1'+words(0)+b'msf1hevxiso8')
    movie = box(b'mvhd', words(0, 0, 0, 1200, length, 65536, 0, 0, 0, *MATRIX, *([0]*6), 4))
    payload, tracks = b'', []
    for track, s in enumerate(streams, 1):
        scale = [1200, 2400, 600][track-1]

        def media(t):
            require((t*scale) % 1200 == 0, 'fractional fixture')
            return t*scale//1200

        offsets = [media(lead+ticks[i]-j*100) for j, i in enumerate(s.order)]
        require(version or min(offsets) >= 0, 'negative unsigned offset')
        table = box(b'ctts', words(version << 24, N) +
                    b''.join(words(1, v & 0xffffffff) for v in offsets))
        bounds = (max(0, -min(offsets)), min(offsets), max(offsets), media(lead), media(lead+1200))
        table += box(b'cslg', words(version << 24)+struct.pack('>5q' if version else '>5i', *bounds))
        entries = [words(size, 0xffffffff if start is None else media(start+lead), 65536)
                   for start, size in edits]
        elst = box(b'edts', box(b'elst', words(0, len(entries))+b''.join(entries)))
        sync = list(s.sync)
        if name == 'false-sync':
            sync.append(s.order.index(10))
        tracks.append(visual(track, (s.config, s.units, s.frames), len(ftyp)+8+len(payload),
                             sorted(sync), timing=table, edits=elst, length=length))
        payload += b''.join(s.units)
    path = root/f'{name}.heics'
    path.write_bytes(ftyp+box(b'mdat', payload)+box(b'moov', movie+b''.join(tracks)))
    return path


def original(path, threads, mode, alpha, step):
    # Preserve the successfully delivered frames when libheif reports a
    # missing delayed frame. No other error is an acceptable comparison.
    p = subprocess.run([WORK/'bin/reference', path, str(threads), mode],
                       capture_output=True, timeout=120)
    missing = p.returncode == 1 and b'Did not decode all frames' in p.stderr
    require(p.returncode == 0 or (mode != 'packets' and missing), p.stderr[:256])
    out = io.BytesIO(p.stdout)
    track, w, h, movie_scale, length, scale = numbers(out)
    require(track == 1 and movie_scale == scale, 'unexpected reference clock')
    result = []
    while line := numbers(out):
        if mode == 'packets':
            delta, size = line
        else:
            pts, delta, width, height, bits, chroma = line
            require((pts, width, height, bits, chroma) == (len(result)*step, w, h, 8, 420),
                    'unexpected reference frame')
            size = w*h*3//2 + (w*h if alpha else 0)
        data = out.read(size)
        require(len(data) == size and delta == step, 'truncated reference or unexpected stts')
        result.append(data)
    return (w, h, scale, length), result, missing


def verify_reference(path, alpha, step):
    header, packets, _ = original(path, 1, 'packets', alpha, step)
    frames = None
    for mode in ('sequence', 'edited'):
        for threads in (1, 4):
            info, output, missing = original(path, threads, mode, alpha, step)
            require(info == header and (frames is None or output == frames),
                    'libheif edit modes or threads differ')
            require(missing == (len(output) < len(packets)), 'unexpected libheif end status')
            frames = output
    return header, packets, frames


def verify_ffmpeg(path, streams, ticks):
    for j, s in enumerate(streams):
        fmt = 'gray' if j else 'yuv420p'
        require(ffmpeg(path, j, fmt) == b''.join(s.frames), 'muxed FFmpeg native planes')
        frames = json.loads(subprocess.check_output(
            ['ffprobe', '-v', 'error', '-select_streams', str(j), '-of', 'json',
             '-show_entries', 'frame=pts,pict_type', path], timeout=60))['frames']
        require([f['pts'] for f in frames] == [t*[1200, 2400, 600][j]//1200 for t in ticks[:-1]],
                'FFmpeg composition timestamps')
        if not j:
            require(any(f['pict_type'] == 'B' for f in frames), 'no B pictures')


def project(order, ticks, edits):
    # Independent intersection in display order, including repeated cuts.
    result = []
    clock = 0
    for start, length in edits:
        if start is not None:
            selected = [(i, max(start, a), min(start+length, b))
                        for i, (a, b) in enumerate(zip(ticks, ticks[1:]))
                        if a < start+length and b > start]
            # Sequential playback reconstructs from the beginning, including
            # references needed before the first selected frame.
            end = 1+max(order.index(i) for i in range(selected[-1][0]+1))
            for i, a, b in selected:
                result.append((i, order.index(i), end, clock+a-start, b-a))
        clock += length
    return result


def check(path, name, streams, version, ticks, edits):
    alpha = name == 'anim' or len(streams) == 3
    delta = 80 if name == 'anim' else 100
    header, packets, reference = verify_reference(path, alpha, delta)
    w, h, scale, length = header
    if name == 'anim':
        require(header == (176, 128, 1000, 1360) and len(packets) == len(reference) == 17,
                'public Alpha track')
        yuv = ffmpeg(path, 0, 'yuvj420p')
        opacity = ffmpeg(path, 1, 'gray')
        size = w*h*3//2
        require(opacity == bytes([255])*(w*h*17) and len(yuv) == 17*size, 'public Alpha planes')
        planes = [yuv[i*size:(i+1)*size]+opacity[i*w*h:(i+1)*w*h] for i in range(17)]
        require(planes == reference, 'public YUV and Alpha vs libheif')
        probe = json.loads(subprocess.check_output(
            ['ffprobe', '-v', 'error', '-of', 'json', '-show_entries',
             'frame=stream_index,pts,duration', path], timeout=60))['frames']
        for j in (0, 1):
            require([(f['pts'], f['duration']) for f in probe if f['stream_index'] == j] ==
                    [(i*80, 80) for i in range(17)], 'public Alpha timing')
        order = ref_indices = list(range(17))
        lead = 0
    elif name == 'C041':
        require(header == (1920, 1080, 1000, 2000) and len(packets) == len(reference) == 9,
                'Nokia track')
        require(b''.join(reference[1:]) == ffmpeg(path, 0, 'yuv420p'), 'Nokia visible frames')
        probe = json.loads(subprocess.check_output(
            ['ffprobe', '-v', 'error', '-of', 'json', '-show_entries', 'frame=pts,duration',
             path], timeout=60))['frames']
        require([(f['pts'], f['duration']) for f in probe] == [(i*100, 100) for i in range(8)],
                'Nokia timing')
        order = [-1]+list(range(8))
        lead = 100
        planes = reference[1:]
        ref_indices = list(range(1, 9))
    else:
        s = streams[0]
        require(header == (16, 16, 1200, sum(n for _, n in edits)) and packets == s.units,
                'libheif packet bytes or clocks')
        # The pinned reference misses the last picture before the second
        # IDR in the closed GOP, and the final picture in both GOP layouts.
        absent = {'closed': {7, 11}, 'radl': {4, 11}}.get(name, {11})
        delivered = [i for i in range(N) if i not in absent]
        require(reference == [b''.join(st.frames[i] for st in streams[:2]) for i in delivered],
                'libheif reordered YUV or attached Alpha')
        ref_indices = [delivered.index(i) if i in delivered else None for i in range(N)]
        # For edits, project from independently decoded lossless source
        # frames. Do not use the MP4 demuxer's handling of partial edits.
        if edits == [(0, 1200)]:
            verify_ffmpeg(path, streams, ticks)
        order = s.order
        lead = 300 if version == 0 else 0
        planes = [b''.join(st.frames[i] for st in streams) for i in range(N)]
    expected = project(order, ticks, edits)
    results = []
    for threads in (1, 4):
        data, error = invoke('rust', path, threads, 'reorder')
        require(data and (not results or data == results[0]), error or 'thread mismatch')
        results.append(data)
    out = io.BytesIO(results[0])
    require(numbers(out) == (w, h, scale, ticks[-1], length, len(order), int(alpha)+int(len(streams) == 3)),
            'Rust track or clock')
    for j, i in enumerate(order):
        timing = (-(1 << 63), 0, 0) if i < 0 else (lead+ticks[i], ticks[i], ticks[i+1]-ticks[i])
        require(numbers(out) == (j*delta, delta, *timing, len(packets[j])) and
                out.read(len(packets[j])) == packets[j], f'physical sample {j}')
    require(numbers(out) == (len(expected), 0), 'display count or thumbnail')
    rows = []
    for _ in range(len(expected)):
        physical, end, index, pts, duration, hint, a, b, c = numbers(out)
        display, sample, limit, start, dt = expected[index]
        restart = 0 if not streams or display < 8 else order.index(8)
        declared = order.index(10) if name == 'false-sync' and display >= 10 else restart
        require((physical, end, pts, duration, hint, a, b, c) ==
                (sample, limit, start, dt, declared, restart, restart, restart),
                f'{name} frame {index}: timing, input limit or restart')
        pixels = out.read(len(planes[display]))
        require(pixels == planes[display], f'{name} frame {index}: native planes')
        ref_index = ref_indices[display]
        matched = ref_index is not None
        if matched:
            require(pixels.startswith(reference[ref_index]), 'reference picture or Alpha')
        rows.append(dict(case=name, index=index, sample=sample, input_end=end, dts=delta*sample,
                         cts=lead+ticks[display], pts=pts, duration=duration, timescale=scale,
                         declared=hint, restart=restart, libheif_frames=len(reference),
                         libheif_index=ref_index if matched else 'missing',
                         libheif_end='eof' if len(reference) == len(packets) else 'decoder-error',
                         alpha=alpha, depth=len(streams) == 3, threads_1_4_suffix_equal=True,
                         planes_sha256=sha256(pixels).hexdigest()))
    require(not out.read(1) and sorted(r['index'] for r in rows) == list(range(len(expected))),
            'missing or extra display frame')
    print(name, len(rows), 'positions, libheif delivered', len(reference), 'of', len(packets),
          'pictures', flush=True)
    return sorted(rows, key=lambda r: r['index'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=WORK/'data')
    parser.add_argument('--download', action='store_true')
    parser.add_argument('--output', type=Path, default=WORK/'reorder.csv')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(args.output.resolve() != BASELINE.resolve(), 'do not overwrite baseline')
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output.parent) as tmp:
        root = Path(tmp)
        rows = check(source(C041, args.data, args.download), 'C041', [], 1,
                     list(range(0, 801, 100)), [(0, 800), (None, 1200)])
        rows.extend(check(alpha_sample(args.data, args.download), 'anim', [], None,
                          list(range(0, 1361, 80)), [(0, 1360)]))
        cra = encode(root, 1, 3, True)
        (root/'closed').mkdir()
        closed = encode(root/'closed', 1, 3)
        (root/'radl').mkdir()
        radl = encode(root/'radl', 1, 3, radl=True)
        triple = [cra, encode(root, 2, 1), encode(root, 3, 0)]
        require(len({tuple(s.order) for s in triple}) == 3, 'identical track permutations')
        cfr = list(range(0, 1201, 100))
        vfr = [t+10*(i % 2) for i, t in enumerate(cfr)]
        full = [(0, 1200)]
        clips = [(60, 100), (None, 20), (520, 170), (830, 370), (100, 100), (820, 40)]
        for name, streams, version, ticks, edits in [
                ('closed', [closed], 0, cfr, full), ('open', [cra], 1, cfr, full),
                ('radl', [radl], 1, cfr, full),
                ('variable', [cra], 1, vfr, full), ('cuts', [cra], 0, cfr, clips),
                ('false-sync', [cra], 1, cfr, full), ('three-track', triple, 0, cfr, full),
                ('three-cuts', triple, 1, vfr, clips)]:
            path = fixture(root, name, streams, version, ticks, edits)
            rows.extend(check(path, name, streams, version, ticks, edits))
        report = root/'reorder.csv'
        with report.open('w', encoding='utf-8', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(rows)
        if args.check:
            require(report.read_bytes() == BASELINE.read_bytes(), 'HEIC composition baseline changed')
        report.replace(args.output)
    print(len(rows), 'positions,', 6*len(rows), 'seeks with full suffix comparison')


if __name__ == '__main__':
    main()
