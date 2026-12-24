# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare seeks against the complete sequential replay and fresh libavif decoders."""
from io import BytesIO
import subprocess

from run import check


def header(stream):
    line = stream.readline(128)
    check(line.endswith(b'\n'), 'missing frame header')
    return tuple(map(int, line.split()))


def sync_points(clip, i):
    color = max(k for k in clip.sync if k <= i)
    alpha = -1
    if clip.alpha:
        keys = (0, 2, 3, 4) if clip.name == 'alpha-12' else (0,)
        alpha = max(k for k in keys if k <= i)
    depth = 0 if clip.depth_map else -1
    # All supplied visual tracks share the color sync points. The 12-bit
    # alpha track has one additional point that color cannot use.
    return color, alpha, depth, color


def layout(clip):
    return clip.width, clip.height, clip.depth, clip.chroma, clip.depth * clip.alpha


def compare_bytes(stream, expected, where):
    check(stream.read(len(expected)) == expected, where + ': pixel mismatch')


def nth(payload, clip, reference):
    stream = BytesIO(payload)
    pts = 0
    statuses = []
    for i, delta in enumerate(clip.durations):
        sync = sync_points(clip, i)[-1]
        status = 2 if clip.hidden_alpha and i == 1 else 1 if clip.name == 'split' and i == 1 else 0
        where = f'libavif NthImage {clip.name} frame {i}'
        check(header(stream) == (i, sync, clip.scale, pts, delta, status), where + ': seek or timing')
        pts += delta
        statuses.append(('same', 'decode-color-failed', 'missing-alpha')[status])
        if status:
            continue
        check(header(stream) == (*layout(clip), 0), where + ': layout')
        compare_bytes(stream, reference[i].yuv, where)
        compare_bytes(stream, reference[i].expanded, where + ' alpha')
    check(not stream.read(1), 'unexpected extra libavif seek data')
    return statuses


def verify(payload, clip, reference, passes, statuses, timeline=None):
    stream = BytesIO(payload)
    rows = []
    if timeline is None:
        timeline = (sum(clip.durations), [(i, sum(clip.durations[:i]), d)
                                         for i, d in enumerate(clip.durations)])
    duration, spans = timeline
    for number in reversed(range(len(spans) * passes)):
        play, index = divmod(number, len(spans))
        i, start_pts, delta = spans[index]
        pts = play * duration + start_pts
        color, alpha, depth, common = sync_points(clip, i)
        missing = clip.hidden_alpha and i == 1
        start = -1 if missing else 0 if clip.name == 'split' else common
        ticks = 1 if delta == 1 else 2
        where = f'{clip.name} seek {number}'
        check(header(stream) == (number, pts, delta, color, alpha, depth, common, start, ticks),
              where + ': position or synchronization')
        if missing:
            check(header(stream) == (-1,), where + ': missing alpha accepted')
        else:
            frame = reference[i]
            check(header(stream) == (*layout(clip), clip.depth * clip.depth_map,
                                     int(clip.alpha and not frame.limited)), where + ': layout')
            for plane in ('yuv', 'alpha', 'depth'):
                compare_bytes(stream, getattr(frame, plane), where + ' ' + plane)
        rows.append(dict(play=play, index=i, number=number, pts=pts, duration=delta,
                         timescale=clip.scale, color_sync=color, alpha_sync='' if alpha < 0 else alpha,
                         depth_sync='' if depth < 0 else depth, common_sync=common,
                         restart='' if missing else start, timestamp_checks=ticks,
                         rust='missing-alpha' if missing else 'fallback' if start != common else 'same',
                         libavif_nth=statuses[i]))
    check(not stream.read(1), 'unexpected extra Rust seek data')
    return rows[::-1]


def compare(path, clip, reference, passes, rust, reader):
    # NthImage addresses one physical media pass. Compare the same reference
    # to every repetition, with a continuous PTS on the Rust side.
    raw = subprocess.check_output([reader, 'nth', path], timeout=180)
    statuses = nth(raw, clip, reference)
    del raw
    first = None
    for threads, delay in [(1, 1), (4, 1), (4, 4)]:
        with path.open('rb') as src:
            raw = subprocess.check_output([rust, '--seek', str(threads), str(passes), str(delay)],
                                          stdin=src, timeout=300)
        rows = verify(raw, clip, reference, passes, statuses)
        del raw
        if first is None:
            first = rows
        check(first == rows, f'{path.name} seek thread mismatch')
    return first
