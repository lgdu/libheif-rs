#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""AAC edit, delay, sample-description and variable-frame-rate interop."""
import argparse
import csv
from fractions import Fraction as F
import io
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from interop import ROOT, require, run
from joint import (compare, digest, execute, ffmpeg, gst, native, packet_map,
                   planes, reference, reference_audio)

# Audible windows in media ticks (48 kHz, except rounded at 44.1 kHz). Source AAC encoder delay is 1024.
EDITS = {
    'rounded': [(1024, 9854)],
    'primed': [(1024, 12288)],
    'tail': [(1024, 12000)],
    'clip': [(3072, 8016)],
    'inside': [(1357, 8016)],
    'delay': [(1024, 8016)],
    'gap': [(-1, 960), (1024, 7056)],
    'splice': [(1024, 4096), (8192, 3920)],
    'fraction': [(1024, 12288)],
    'multi': [(1024, 12288)],
    'channels': [(1024, 12288)],
}
HEADER = ('codec case handler frames movie_scale sample_rate packets descriptions switches media_ticks '
          'start audible_ticks gaps packet_copy rust_windows rust_planes libheif_color '
          'libheif_alpha libheif_audio ffmpeg_color ffmpeg_alpha ffmpeg_pcm ffmpeg_samples '
          'gst_video gst_samples gst_start gst_end gst_pcm')
VFR = 'codec case frames duration ffmpeg_mov gst_mov ffmpeg_apng apng_delays'


def words(*numbers):
    return struct.pack('>'+str(len(numbers))+'I', *numbers)


def box(kind, data):
    return words(8+len(data))+kind+data


def chunks(data):
    while data:
        size, kind = struct.unpack('>I4s', data[:8])
        require(8 <= size <= len(data), 'fixture box')
        yield kind, data[8:size]
        data = data[size:]


def child(data, name):
    for tag in name.split('/'):
        found = [v for k, v in chunks(data) if k == tag.encode()]
        require(len(found) == 1, name)
        data = found[0]
    return data


def describe(data):
    return child(data, 'moov/trak/mdia/minf/stbl/stsd')[8:]


def multi(first, second, path):
    # Start with two independent FFmpeg encodes. Build three chunks with
    # description indices 1,2,1 and their own complete access units.
    a, b = first.read_bytes(), second.read_bytes()
    require(describe(a) != describe(b), 'identical descriptions')
    def packets(data):
        sizes = child(data, 'moov/trak/mdia/minf/stbl/stsz')
        require(sizes[:12] == words(0, 0, 13), 'source packet count')
        raw = child(data, 'mdat')
        result = []
        for n in struct.unpack('>13I', sizes[12:]):
            result.append(raw[:n])
            raw = raw[n:]
        require(not raw, 'audio payload length')
        return result
    aa, bb = packets(a), packets(b)
    units = aa[:4]+bb[4:9]+aa[9:]
    prefix = a.index(b'mdat')+4
    require(a.index(b'moov') > prefix, 'source chunk layout')
    offsets = [prefix+sum(map(len, units[:i])) for i in (0, 4, 9)]
    replacements = {
        b'mdat': b''.join(units),
        b'stsd': words(0, 2)+describe(a)+describe(b),
        b'stsc': words(0, 3, 1, 4, 1, 2, 5, 2, 3, 4, 1),
        b'stsz': words(0, 0, len(units), *map(len, units)),
        b'stco': words(0, 3, *offsets),
    }
    def rebuild(data):
        out = bytearray()
        for k, v in chunks(data):
            if k in (b'moov', b'trak', b'mdia', b'minf', b'stbl'):
                v = rebuild(v)
            out.extend(box(k, replacements.get(k, v)))
        return bytes(out)
    path.write_bytes(rebuild(a))


def fixtures(folder):
    def encode(name, ticks, channels, bitrate, seed):
        file = folder/(name+'.m4a')
        execute('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i',
                f'anoisesrc=sample_rate=48000:seed={seed}:duration={ticks/48000}',
                '-ac', channels, '-c:a', 'aac', '-b:a', bitrate, '-movie_timescale', 48000, file)
        return file
    mono = encode('mono', 12288, 1, '96k', 32)
    tail = encode('tail', 12000, 1, '96k', 32)
    variant = encode('variant', 12288, 1, '64k', 51)
    stereo = encode('stereo', 12288, 2, '128k', 75)
    files = {k: mono for k in EDITS}
    files['tail'] = tail
    for name, other in [('multi', variant), ('channels', stereo)]:
        files[name] = folder/(name+'.m4a')
        multi(mono, other, files[name])
    files['rounded'] = folder/'rounded.m4a'
    execute('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i',
            'anoisesrc=sample_rate=44100:seed=52:duration=0.22345', '-c:a', 'aac', '-b:a', '96k',
            '-movie_timescale', 1000, files['rounded'])
    return files


def index(work, f):
    raw = io.BytesIO(run(work/'rust', 'audio-read', 'audio', f).stdout)
    def numbers():
        return tuple(map(int, raw.readline().split()))
    movie, scale, length, duration, descriptions, n, count = numbers()
    require(scale in (44100, 48000), 'audio clock')
    edits = []
    for _ in range(n):
        dt, start, rate = numbers()
        require(rate == 65536, 'audio speed')
        edits.append((start, F(dt*scale, movie)))
    packets = []
    for _ in range(count):
        dts, dt, desc, size = numbers()
        packets.append((dts, dt, desc, digest(raw.read(size))))
    windows = [tuple(map(int, line.split())) for line in raw]
    if scale == 44100 and movie == 1000:
        require(length == 224 and edits == [(1024, F(223*44100, 1000))], 'rounded source')
        require(sum(x[-1] for x in windows) == 9854, 'rounded audio coverage')
    else:
        require(length*scale == sum(dt for _, dt in edits)*movie, 'tkhd clock')
    return movie, duration, descriptions, packets, edits, windows


def pcm(file, raw=False):
    return execute('ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-threads', 1,
                   '-ignore_editlist', int(raw), '-i', file, '-map', '0:a:0', '-ac', 1,
                   '-f', 's16le', '-')


def regions(packets, edits):
    # Independent exhaustive intersection over every access unit.
    out = []
    pos = 0
    for start, length in edits:
        if start != -1:
            for i, (dts, dt, desc, _) in enumerate(packets):
                a, b = max(start, dts), min(start+length, dts+dt)
                if b > a:
                    out.append((i, desc, pos+a-start, a-dts, b-a))
        pos += length
    return out

def table(file):
    tracks = chunks(child(file.read_bytes(), 'moov'))
    t, = [d for k, d in tracks if k == b'trak' and child(d, 'mdia/hdlr')[8:12] == b'soun']
    boxes = child(t, 'mdia/minf/stbl')
    return {k: v for k, v in chunks(boxes) if k in (b'stsd', b'sgpd', b'sbgp')}


def source_audio(work, f):
    _, _, n, packets, edits, windows = index(work, f)
    require(edits[0][0] == 1024 and windows[0][0] == 1, 'encoder priming')
    require([p[2] for p in packets] == ([1]*4+[2]*5+[1]*4 if n == 2 else [1]*len(packets)),
            'description switch')
    groups = table(f)
    require(set(groups) == {b'stsd', b'sgpd', b'sbgp'}, 'AAC recovery groups')
    return packets, groups, pcm(f, True)


def playback(f):
    end, rows = gst(f, 'pcm')
    require(end == 'eos' and rows, 'audio playback')
    return rows


def check_audio(work, f, case, origin, input_pcm, input_gst):
    movie, duration, n, packets, edits, windows = index(work, f)
    original, groups, raw = origin
    require(packets == original and table(f) == groups, 'packet table or recovery changed')
    require(duration == sum(x[1] for x in packets), 'last delta')
    require(edits == EDITS[case] and windows == regions(original, EDITS[case]), 'edit windows')
    rate = 44100 if case == 'rounded' else 48000
    require(movie == {'fraction': 240000, 'rounded': 441000}.get(case, 48000), 'movie scale')
    # Decode *without* demuxer trimming. The independent oracle slices the
    # unedited FFmpeg source, while the candidate uses Rust packet windows.
    actual = pcm(f, True)
    require(raw == actual, 'untrimmed decoder output')
    visible = b''.join(raw[2*t:2*(t+d)] for t, d in EDITS[case] if t != -1)
    heard = bytearray()
    for i, _, _, offset, dt in windows:
        start = packets[i][0]+offset
        heard += actual[2*start:2*(start+dt)]
    require(visible == heard, 'PCM offsets')
    default = pcm(f)
    require(default == input_pcm, 'default FFmpeg output changed after export')
    status = ('exact' if default == visible else
              'tail' if default.startswith(visible) else
              'short' if visible.startswith(default) else 'different')
    rows = playback(f)
    gst_same = 'same' if rows == input_gst else 'different'
    start = round(rows[0][1]*rate/10**9)
    end = round((rows[-1][1]+rows[-1][2])*rate/10**9)
    switches = sum(x[2] != y[2] for x, y in zip(packets, packets[1:]))
    return ([movie, rate, len(packets), n, switches, duration, packets[windows[0][0]][0]+windows[0][3],
             len(heard)//2, sum(d for t, d in EDITS[case] if t == -1)],
            [status, len(default)//2], [sum(r[4] for r in rows), start, end, gst_same])


def gst_video(file, size, expected, layout):
    end, rows = gst(file, 'video')
    if end == 'eos' and not rows:
        return 'no-video'
    require(end == 'eos', 'video playback')
    actual = []
    for fmt, value, t, d, w, h in rows:
        require((w, h) == size and fmt == layout, 'playbin video geometry')
        actual.append((value, F(t, 10**9), F(d, 10**9)))
    tol = F(1, 10**9)
    status = compare(actual, expected, tolerance=tol)[0]
    if status == 'timing' and all(abs(x[1]-y[1]) <= tol for x, y in zip(actual, expected)):
        return 'duration'
    return status


def check_visual(work, f, src, original):
    info, rows = src
    size = info[:2]
    require(src == native(work, f, 1) == native(work, f, 4), 'Rust playback changed')
    tracks = packet_map(f)
    require(set(tracks) == {1, 2, 3}, 'stream count')
    for key, (stream, packets) in tracks.items():
        prev, before = original[key]
        require(stream['extradata_hash'] == prev['extradata_hash'], 'config hash')
        for tag in ('data_hash', 'pts', 'dts', 'duration'):
            require([p.get(tag) for p in packets] == [p.get(tag) for p in before], tag)
    color, masks = planes(rows, 0), planes(rows, 1)
    ref = reference(work, f, 1, size, color, masks)
    ff = [compare(ffmpeg(f, tracks[i+1][0]['index']), expected)[0]
          for i, expected in enumerate([color, masks])]
    gv = gst_video(f, size, color, 'I420')
    return [*ref, reference_audio(work, f)], ff, gv


def preview(args, tmp, file, codec, case):
    info, rgba = native(args.work, file, 4, True)
    expected = planes(rgba, 0)
    statuses = []
    for ext in ('mov', 'apng'):
        target = tmp/('preview.'+ext)
        run(args.preview, file, target, 1, '--visual-only')
        statuses.append(compare(ffmpeg(target, 0), expected)[0])
        if ext == 'mov':
            statuses.append(gst_video(target, info[:2], expected, 'RGBA'))
    # APNG's rational delays can be more precise than FFmpeg's demux clock.
    raw = target.read_bytes()
    require(raw.startswith(b'\x89PNG\r\n\x1a\n'), 'PNG signature')
    pos = 8
    delays = []
    while pos < len(raw):
        size, kind = struct.unpack('>I4s', raw[pos:pos+8])
        if kind == b'fcTL':
            delays.append(F(*struct.unpack('>HH', raw[pos+28:pos+32])))
        pos += size+12
    require(pos == len(raw) and delays == [r[2] for r in expected], 'APNG frame control')
    return [codec, case, len(rgba), sum(d for _, _, d in rgba), *statuses, 'exact']


def exercise(args, tmp, source, codec, case, origin):
    work = args.work
    file = tmp/('source.'+codec)
    run(work/'rust', 'audio-write', codec, file, case, source)
    src = native(work, file, 1)
    durations = ([F(1001, 30000)]*8 if case == 'fraction'
                 else [F(n, 1000) for n in (20, 28, 12, 17, 23, 20, 20, 27)])
    pos = F(0)
    require(len(src[1]) == 8, 'source frame count')
    for (_, t, d), dt in zip(src[1], durations):
        require(t == pos and d == dt, 'independent frame timing')
        pos += dt
    original = packet_map(file)
    input_pcm, input_gst = pcm(file), playback(file)
    for handler in ('vide', 'pict'):
        target = tmp/(handler+'.'+codec)
        result = run(work/'rust', 'export', codec, file, handler, 1, 'true', target)
        require(result.stdout.split()[:4] == [b'1', b'8', b'0', b'0'], 'visual export')
        audio, ff_pcm, gst_pcm = check_audio(work, target, case, origin, input_pcm, input_gst)
        ref, ff, gv = check_visual(work, target, src, original)
        row = [codec, case, handler, 8, *audio, 'exact', 'exact', 'exact', *ref, *ff,
               *ff_pcm, gv, *gst_pcm]
        require(len(row) == len(HEADER.split()), 'row')
        print(*row, flush=True)
        yield row


def save(args, name, header, rows):
    text = io.StringIO()
    output = csv.writer(text, lineterminator='\n')
    output.writerow(header.split())
    output.writerows(rows)
    data = text.getvalue().encode()
    (args.work/name).write_bytes(data)
    if args.check:
        require((ROOT/'docs'/name).read_bytes() == data, name+' changed')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--preview', type=Path, default=ROOT/'target/release/examples/alpha_playback')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    rows, vfr = [], []
    with TemporaryDirectory(dir=args.work) as folder:
        files = fixtures(Path(folder))
        sources = {f: source_audio(args.work, f) for f in sorted(set(files.values()))}
        for case, source in files.items():
            for codec in ('avif', 'heic'):
                print('checking', case, codec, flush=True)
                with TemporaryDirectory(dir=folder) as tmp:
                    temp = Path(tmp)
                    rows.extend(exercise(args, temp, source, codec, case, sources[source]))
                    if case in ('inside', 'multi', 'fraction'):
                        r = preview(args, temp, temp/('pict.'+codec), codec, case)
                        print('preview', *r, flush=True)
                        vfr.append(r)
    save(args, 'sequence-audio.csv', HEADER, rows)
    save(args, 'sequence-vfr.csv', VFR, vfr)


if __name__ == '__main__':
    main()
