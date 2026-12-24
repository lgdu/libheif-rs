#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native planes and integer timing separately from the primary replay."""
import argparse
from dataclasses import dataclass, replace
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

import official
import playback
import selection
import seek
from seek import header
from run import DEFAULT, check, write

FRAMES = official.REFERENCE.with_name('avif-sequence.csv')
TRACKS = FRAMES.with_name('avif-tracks.csv')
SEEKS = FRAMES.with_name('avif-seek.csv')
DELAY = FRAMES.with_name('avif-delay.csv')
EDITS = FRAMES.with_name('avif-edits.csv')
NETFLIX = ('av1-avif', 'testFiles/Netflix/avis/Chimera-AV1-10bit-480x270.avif')
ANDROID = selection.CHIMERA
COLORS = ('libavif', 'tests/data/colors-animated-8bpc.avif')
SPLIT = ('libavif', 'tests/data/poc_b_506387278.avif')


@dataclass(frozen=True)
class Clip:
    name: str
    track_id: int
    width: int
    height: int
    depth: int
    movie_scale: int
    movie_ticks: int
    scale: int
    durations: tuple[int, ...]
    chroma: int = 1
    alpha: bool = False
    depth_map: bool = False
    audio: bool = False
    sync: tuple[int, ...] = (0,)
    hidden_alpha: bool = False
    play_count: int = 1

    @property
    def count(self):
        return len(self.durations)

    @property
    def header(self):
        return self.track_id, self.width, self.height, self.movie_scale, self.movie_ticks, self.scale

    @property
    def repeat(self):
        return self.movie_ticks == INFINITE


INFINITE = (1 << 64) - 1
CHIMERA = Clip('Chimera', 2, 480, 270, 10, 600, 2377, 24000, (1001,)*95)
COLOR = Clip('colors', 1, 150, 150, 8, 30, 5, 30, (1,)*5)
BOUNDARY = Clip('split', 1, 128, 64, 8, 30, 2, 30, (1, 1), sync=(0, 1))
VFR = Clip('vfr', 1, 64, 64, 8, 90000, 750, 90000, (100, 250, 400))
VFR_LOOP = replace(VFR, name='vfr-loop', movie_ticks=2250, play_count=3)
ALPHA = Clip('alpha-video', 1, 640, 480, 8, 600, 1152, 25000, (1000,)*48, alpha=True)
BAD = Clip('hidden-alpha', 1, 64, 64, 8, 10, INFINITE, 10, (1, 1),
           chroma=3, alpha=True, hidden_alpha=True)
TWELVE = Clip('alpha-12', 1, 64, 64, 12, 1, INFINITE, 1, (1,)*5,
              chroma=2, alpha=True, sync=(0, 2, 3))
COVERAGE = Clip('alpha-8', 1, 150, 150, 8, 30, INFINITE, 30, (5,)*5, alpha=True)
DEPTH = Clip('depth', 1, 150, 150, 8, 30, INFINITE, 30, (5,)*5, depth_map=True)
AUDIO = Clip('audio', 1, 150, 150, 8, 600, 102, 30, (1,)*5, audio=True)


def alpha_path(case):
    return case[0], case[1].rsplit('/', 1)[0]+'/alpha_video.avif'


CLIPS = {
    NETFLIX: CHIMERA, ANDROID: CHIMERA, COLORS: COLOR, SPLIT: BOUNDARY,
    alpha_path(NETFLIX): ALPHA, alpha_path(ANDROID): ALPHA,
    ('libavif', 'tests/data/animated_alpha_sample_without_shown_frame.avif'): BAD,
    ('libavif', 'tests/data/colors-animated-12bpc-keyframes-0-2-3.avif'): TWELVE,
    ('libavif', 'tests/data/colors-animated-8bpc-alpha-exif-xmp.avif'): COVERAGE,
    ('libavif', 'tests/data/colors-animated-8bpc-depth-exif-xmp.avif'): DEPTH,
    ('libavif', 'tests/data/colors-animated-8bpc-audio.avif'): AUDIO,
}


@dataclass(frozen=True)
class Frame:
    yuv: bytes
    alpha: bytes
    depth: bytes
    expanded: bytes
    limited: bool


def frames(payload, clip, reader, passes=1):
    stream = BytesIO(payload)
    avif = reader == 'libavif'
    rust = reader == 'rust'
    if avif:
        count, scale, duration, repeats = header(stream)
        check((count, scale, duration) == (clip.count, clip.scale, sum(clip.durations)),
              'libavif timeline')
        # libavif counts extra plays. -2 means no repeat count was specified.
        expected = -1 if clip.repeat else clip.play_count - 1
        check(repeats == expected or (expected == 0 and repeats == -2), 'libavif repetitions')
    else:
        check(header(stream) == clip.header, f'{reader} {clip.name}: track metadata')
        plays, alpha, depth, *extra = header(stream)
        check((alpha, depth) == (2*clip.alpha, 2*clip.depth_map), 'auxiliary track IDs')
        if rust:
            check(plays == (0 if clip.repeat else clip.play_count), 'play count')
            check(extra == [int(clip.audio), 100 if clip.audio else clip.movie_ticks],
                  'audio or track length')
        else:
            # libheif returns zero for a non-repeating identity edit.
            expected = 0xffffffff if clip.repeat else clip.play_count
            check(plays == expected or (expected == 1 and plays == 0), 'libheif repetitions')
    w, h, d, c = clip.width, clip.height, clip.depth, clip.chroma
    plane = w*h*(1 if d == 8 else 2)
    chroma = (w if c == 3 else (w+1)//2) * ((h+1)//2 if c == 1 else h)
    length = plane + 2*chroma*(1 if d == 8 else 2)

    def take(n):
        data = stream.read(n)
        check(len(data) == n, f'{clip.name} {reader}: short planes')
        return data

    pts = 0
    for i in range(1 if clip.hidden_alpha else passes*clip.count):
        delta = clip.durations[i % clip.count]
        fields = header(stream)
        check(fields[:8] == (pts, delta, w, h, d, c, d*clip.alpha, d*(clip.depth_map and not avif)),
              f'{clip.name} frame {i} {reader}: timing or layout {fields}')
        flags = {(0,), (1,)} if clip.alpha else {(0,)}
        check(fields[8:] in (flags if rust else {()}), 'unexpected range flag')
        pts += delta
        yuv = take(length)
        alpha = take(plane) if clip.alpha else b''
        depth = take(plane) if clip.depth_map and not avif else b''
        limited = rust and clip.alpha and fields[8] == 0
        expanded = take(plane) if limited else alpha
        yield Frame(yuv, alpha, depth, expanded, limited)
    check(not stream.read(1), f'{clip.name} {reader}: unexpected extra output')


def packets(payload, original, clip):
    stream, reference = BytesIO(payload), BytesIO(original)
    check(header(reference) == clip.header, 'libheif raw sample metadata')
    check(header(stream) == clip.header, 'sample index metadata')
    count, duration, size = header(stream)
    check((count, duration) == (clip.count, sum(clip.durations)), 'sample timeline')
    check(size >= 4 and len(stream.read(size)) == size, 'missing av1C')
    for i in range(count):
        pts, delta, sync, size = header(stream)
        check((pts, delta, sync) == (sum(clip.durations[:i]), clip.durations[i],
                                    int(i in clip.sync)), f'{clip.name} sample {i}')
        data = stream.read(size)
        check(0 < size == len(data), 'sample extent')
        check(header(reference) == (delta, size) and reference.read(size) == data,
              f'{clip.name} sample {i}: libheif raw bytes or duration')
        yield dict(clip=clip.name, index=i, pts=pts, duration=delta, timescale=clip.scale,
                   sync=sync, sample_bytes=size, sample_sha256=sha256(data).hexdigest())
    check(not stream.read(1) and not reference.read(1), 'extra samples')


def has_avis(path):
    with path.open('rb') as f:
        prefix = f.read(4120)
    if prefix[4:8] != b'ftyp':
        return False
    n = int.from_bytes(prefix[:4], 'big')
    start = 8
    if n == 1:
        n, start = int.from_bytes(prefix[8:16], 'big'), 16
    return prefix[start:start+4] == b'avis' or any(
        prefix[i:i+4] == b'avis' for i in range(start+8, min(n, len(prefix)), 4))


def exercise(data, work, reader):
    files = {(repo, name): path for repo, name, path in official.samples(data, False)
             if has_avis(path)}
    check(files.keys() == CLIPS.keys(), 'unexpected avis paths')
    rust, original = (work/'bin'/('official-'+name) for name in ('rust', 'original'))
    rows, tracks, seeks, delays, edits = [], [], [], [], []

    def read(path, program, *args, error=None):
        p = official.invoke([program, *map(str, args)], path)
        check(p.returncode == int(error is not None) and (not error or error in p.stderr),
              f'{path.name} {program.name} {args}: {p.stderr[:180]!r}')
        return p.stdout

    def compare(path, clip, heif_path):
        bad = clip.hidden_alpha
        p = subprocess.run([reader, 'sequence', path], capture_output=True, timeout=90)
        check(p.returncode == (3 if bad else 0), f'libavif {path.name}: {p.stderr[:180]!r}')
        avif = list(frames(p.stdout, clip, 'libavif'))
        del p
        if heif_path != path:
            check(not read(path, original, '--sequence', error=b"No 'pitm' box"),
                  'libheif unexpectedly read Android Chimera')
        payload = read(heif_path, original, '--sequence',
                       error=b'Did not decode all frames' if bad else None)
        native = list(frames(payload, clip, 'libheif'))
        del payload
        # Bound infinite playback. For a finite loop request one extra
        # frame (libheif) or play (Rust) to check the natural end.
        loops = 2 if clip.repeat and not bad else clip.play_count
        finite_loop = loops > 1 and not clip.repeat
        if loops > 1:
            repeated = read(path, original, '--sequence', loops*clip.count + int(finite_loop))
            check(list(frames(repeated, clip, 'libheif', loops)) == native*loops,
                  f'{clip.name}: libheif loop mismatch')
        first = None
        for threads in (1, 4):
            for limit in range(1, loops+1+int(finite_loop)):
                passes = min(limit, loops)
                raw = read(path, rust, '--sequence', threads, limit,
                           error=b'missing alpha picture' if bad else None)
                actual = list(frames(raw, clip, 'rust', passes))
                del raw
                for i, (got, ref, other) in enumerate(zip(actual, native*passes, avif*passes,
                                                           strict=True)):
                    where = f'{clip.name} frame {i}, {threads} threads'
                    check(got.yuv == ref.yuv == other.yuv, where + ': YUV')
                    check(got.depth == ref.depth, where + ': depth')
                    check(got.alpha == ref.alpha, where + ': native alpha')
                    check(got.expanded == other.alpha, where + ': libavif alpha')
                if first is None:
                    first = actual
                check(actual == first*passes, f'{clip.name}: thread or loop mismatch')
        return first, loops, seek.compare(path, clip, first, loops, rust, reader)

    for case, clip in CLIPS.items():
        path = files[case]
        heif_path = files[NETFLIX] if case == ANDROID else path
        raw = read(path, rust, '--sequence', 'packets')
        if case == ANDROID:
            # Only use Netflix as the indirect reference after verifying
            # the full compressed stream, av1C, timing and sync declarations.
            check(raw == read(heif_path, rust, '--sequence', 'packets'), 'Chimera tracks differ')
        cap = [clip.count] if clip.repeat else []
        original_raw = read(heif_path, original, '--packets', *cap)
        samples = list(packets(raw, original_raw, clip))
        output, loops, checks = compare(path, clip, heif_path)
        traced = playback.delayed(path, clip, output, loops, rust, read)
        delays.append(dict(repository=case[0], path=case[1], **traced))
        if case[0] == 'av1-avif' or clip not in (CHIMERA, ALPHA):
            edits.extend(playback.verify_edits(path, clip, output, rust, original, reader, read, frames))
        seeks.extend(dict(repository=case[0], path=case[1], **r) for r in checks)
        print(f'{case[0]} {clip.name}: {len(checks)} seek targets checked', flush=True)
        for row, frame in zip(samples[:len(output)], output, strict=True):
            rows.append(dict(repository=case[0], path=case[1], **row,
                             width=clip.width, height=clip.height, bits=clip.depth,
                             sampling=('400', '420', '422', '444')[clip.chroma],
                             yuv_sha256=sha256(frame.yuv).hexdigest(),
                             alpha_range=('limited' if frame.limited else 'full') if frame.alpha else '',
                             alpha_sha256=sha256(frame.alpha).hexdigest() if frame.alpha else '',
                             expanded_alpha_sha256=sha256(frame.expanded).hexdigest() if frame.alpha else '',
                             depth_sha256=sha256(frame.depth).hexdigest() if frame.depth else ''))
        tracks.append(dict(repository=case[0], path=case[1],
                           result='missing-alpha' if clip.hidden_alpha else 'same',
                           samples=clip.count, rust_frames=len(output),
                           libheif_frames='no-pitm' if case == ANDROID else len(output),
                           libavif_frames=len(output),
                           auxiliary='alpha' if clip.alpha else 'depth' if clip.depth_map else '',
                           audio=int(clip.audio), plays='infinite' if clip.repeat else clip.play_count,
                           passes_checked=loops))
    # The synthetic sequence is outside the public corpus.
    with TemporaryDirectory() as tmp:
        test_file = Path(tmp)/'vfr.avif'
        for clip in (VFR, VFR_LOOP):
            with test_file.open('wb') as dst:
                subprocess.run([original, '--'+clip.name], stdout=dst, timeout=90, check=True)
            first, loops, _ = compare(test_file, clip, test_file)
            playback.delayed(test_file, clip, first, loops, rust, read)
            edits.extend(playback.verify_edits(test_file, clip, first, rust, original, reader, read, frames))
    check(any(d['max_pending'] for d in delays), 'no actual frame latency exercised')
    return rows, sorted(tracks, key=lambda t: (t['repository'], t['path'])), seeks, delays, edits


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True, help='output directory for the five CSV files')
    parser.add_argument('--archive', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    check(sys.byteorder == 'little', 'little-endian host required')
    manifest = json.loads(official.MANIFEST.read_text())
    with TemporaryDirectory() as tmp:
        reader = selection.build(Path(tmp), args.archive, manifest['libavif']['rev'])
        frames_out, tracks_out, seeks_out, delays, edits = exercise(args.data, args.work, reader)
    args.output.mkdir(parents=True, exist_ok=True)
    for ref, result in [(FRAMES, frames_out), (TRACKS, tracks_out), (SEEKS, seeks_out),
                        (DELAY, delays), (EDITS, edits)]:
        output = args.output/ref.name
        check(output.resolve() != ref.resolve(), 'choose a separate output directory')
        write(output, result)
        if args.check:
            check(output.read_bytes() == ref.read_bytes(), ref.name + ' changed')
    print(f'{len(tracks_out)} avis paths, {len(frames_out)} frames checked, including the valid first frame of the negative case. {len(seeks_out)} seek targets, {len(delays)} delayed replays, {len(edits)} edit cases, loop and VFR checks passed.')


if __name__ == '__main__':
    main()
