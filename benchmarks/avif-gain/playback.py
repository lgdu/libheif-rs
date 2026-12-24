# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check edit projections against the independently decoded physical frames."""
from dataclasses import replace
from io import BytesIO
from pathlib import Path
from struct import pack, unpack_from
import subprocess
from tempfile import TemporaryDirectory

from run import check
import seek
from seek import header


# Each entry is (movie duration, signed media start). No media payloads
# are changed. Include cuts into inter pictures, gaps, repeated selections,
# and a restart at a declared sync point that needs an earlier sample.
CASES = {
    'vfr': [('trim', 0, 1, [(620, 5)]),
            ('splice', 1, 1, [(265, 301), (20, -1), (130, 0), (59, 11)]),
            ('repeat', 0, 2, [(240, 300), (98, 52), (12, -1)])],
    'Chimera': [('inter', 1, 1, [(100, 90100), (10, -1), (48, 1010)])],
    'alpha-video': [('alpha-cut', 0, 1, [(51, 41001), (27, 999)])],
    'alpha-12': [('alpha-loop', 1, 2, [(1, -1), (1, 4), (2, 1)])],
    'alpha-8': [('alpha-vfr', 0, 1, [(7, 11), (2, 1), (1, -1)])],
    'depth': [('depth-loop', 1, 2, [(7, 13), (3, -1), (8, 0)])],
    'split': [('continuation', 0, 1, [(1, 1)])],
}


def project(clip, entries):
    """Intersect each edit against every source interval without consulting Rust."""
    spans, pts = [], 0
    for duration, start in entries:
        length, remainder = divmod(duration * clip.scale, clip.movie_scale)
        check(not remainder and length > 0, 'inexact edit fixture')
        if start >= 0:
            offset = 0
            for i, delta in enumerate(clip.durations):
                left = max(start, offset)
                right = min(start+length, offset+delta)
                if left < right:
                    spans.append((i, pts+left-start, right-left))
                offset += delta
            check(start+length <= offset, 'edit beyond media')
        pts += length
    return pts, spans


def boxes(data):
    pos = 0
    while pos < len(data):
        size, kind = unpack_from('>I4s', data, pos)
        if not size:
            size = len(data)-pos
        check(8 <= size <= len(data)-pos, 'expected compact fixture box')
        yield kind, data[pos+8:pos+size]
        pos += size


def box(kind, payload):
    return pack('>I4s', len(payload)+8, kind) + payload


def edited(data, version, plays, entries):
    """Append a replacement movie. Keep all file-relative item/chunk offsets intact."""
    duration = sum(n for n, _ in entries) * plays
    payload = pack('>II', (version << 24) | int(plays > 1), len(entries))
    for size, start in entries:
        payload += pack('>QqI' if version else '>IiI', size, start, 65536)
    edts = box(b'edts', box(b'elst', payload))

    def rewrite(kind, body):
        if kind in (b'mvhd', b'tkhd'):
            width = 8 if body[0] else 4
            index = (12 if kind == b'tkhd' else 8) + 2*width
            body = body[:index] + duration.to_bytes(width, 'big') + body[index+width:]
        elif kind in (b'moov', b'trak'):
            body = b''.join(rewrite(k, v) for k, v in boxes(body) if k != b'edts')
        return box(kind, body) + (edts if kind == b'tkhd' else b'')

    top = list(boxes(data))
    movie, = (body for kind, body in top if kind == b'moov')
    return b''.join(box(b'free' if k == b'moov' else k, v) for k, v in top) + rewrite(b'moov', movie)


def trace(raw, clip, reference, timeline, passes, declared, delay):
    stream = BytesIO(raw)
    duration, spans = timeline
    check(header(stream) == clip.header, 'playback clocks')
    track_ticks = 100 if clip.audio else clip.movie_ticks
    check(header(stream) == (declared, 2*clip.alpha, 2*clip.depth_map, int(clip.audio), track_ticks),
          'playback tracks')
    check(header(stream) == (len(spans), duration), 'playback length')
    peak = 0
    for play in range(passes):
        for index, (i, pts, delta) in enumerate(spans):
            if clip.hidden_alpha and i == 1:
                break
            where = f'{clip.name} play {play} frame {index}'
            source, pending = header(stream)
            check(source == i and 0 <= pending <= delay, where + ': source or latency')
            if index == len(spans)-1:
                check(not pending, where + ': undrained pictures')
            peak = max(peak, pending)
            frame = reference[i]
            expected = (pts+duration*play, delta, *seek.layout(clip), clip.depth*clip.depth_map,
                        int(clip.alpha and not frame.limited))
            check(header(stream) == expected, where + ': timing or layout')
            for plane in ('yuv', 'alpha', 'depth'):
                seek.compare_bytes(stream, getattr(frame, plane), where + ' ' + plane)
            if frame.limited:
                seek.compare_bytes(stream, frame.expanded, where + ' expanded alpha')
    check(not stream.read(1), 'extra frame or trailing data')
    return peak


def physical(clip):
    return sum(clip.durations), [(i, sum(clip.durations[:i]), d)
                                for i, d in enumerate(clip.durations)]


def delayed(path, clip, reference, passes, rust, read):
    raw = read(path, rust, '--sequence', 'delayed', passes,
               error=b'missing alpha picture' if clip.hidden_alpha else None)
    peak = trace(raw, clip, reference, physical(clip), passes, 0 if clip.repeat else clip.play_count, 4)
    return dict(clip=clip.name, passes=passes, frames=len(reference)*passes,
                max_pending=peak, result='missing-alpha' if clip.hidden_alpha else 'same')


def verify_edits(path, clip, reference, rust, original, reader, read, frames):
    with TemporaryDirectory() as tmp:
        target = Path(tmp)/'edited.avif'
        for name, version, plays, entries in CASES.get(clip.name, []):
            target.write_bytes(edited(path.read_bytes(), version, plays, entries))
            test = replace(clip, movie_ticks=sum(n for n, _ in entries) * plays)
            timing = project(clip, entries)
            # libheif 1.23.7 falls back to a single physical pass. Verify it
            # with and without edit-list processing, including the end marker.
            for cap in [(), (100,)]:
                payload = read(target, original, '--sequence', *cap)
                for ref, other in zip(reference, frames(payload, test, 'libheif'), strict=True):
                    check((other.yuv, other.alpha, other.depth) == (ref.yuv, ref.alpha, ref.depth),
                          name + ': libheif physical planes')
                del payload
            avif = subprocess.run([reader, 'sequence', target], capture_output=True, timeout=90)
            if plays > 1:
                check(avif.returncode == 1 and b'entry_count != 1' in avif.stderr and not avif.stdout,
                      name + ': expected libavif repeat-list rejection')
            else:
                check(avif.returncode == 0, name + ': libavif read')
                for ref, other in zip(reference, frames(avif.stdout, test, 'libavif'), strict=True):
                    check((other.yuv, other.alpha) == (ref.yuv, ref.expanded), name + ': libavif planes')
            del avif
            trace(read(target, rust, '--sequence', 'media', 3), test, reference, physical(clip),
                  1, plays, 4)
            for mode, threads in [('edited', 1), ('delayed', 4)]:
                trace(read(target, rust, '--sequence', mode, 3), test, reference, timing,
                      plays, plays, 0 if threads == 1 else 4)
                raw = read(target, rust, '--seek', threads, plays, threads)
                rows = seek.verify(raw, clip, reference, plays, ['']*clip.count, timing)
            yield dict(case=name, clip=clip.name, version=version, plays=plays,
                       edits=' '.join(f'{n}@{s}' for n, s in entries),
                       ticks=timing[0], timescale=clip.scale, frames=len(rows),
                       samples=' '.join(str(i) for i, _, _ in timing[1]),
                       pts=' '.join(str(p) for _, p, _ in timing[1]),
                       durations=' '.join(str(d) for _, _, d in timing[1]),
                       seeks_per_mode=sum(1+r['timestamp_checks'] for r in rows),
                       rust='same', libheif='physical', libavif='reject' if plays > 1 else 'physical')
