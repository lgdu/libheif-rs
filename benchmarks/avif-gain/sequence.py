#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native planes and integer timing separately from the primary replay."""
import argparse
from dataclasses import dataclass
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

import official
import selection
from run import DEFAULT, check, write

FRAMES = official.REFERENCE.with_name('avif-sequence.csv')
TRACKS = FRAMES.with_name('avif-tracks.csv')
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

    @property
    def count(self):
        return len(self.durations)

    @property
    def header(self):
        return self.track_id, self.width, self.height, self.movie_scale, self.movie_ticks, self.scale


CHIMERA = Clip('Chimera', 2, 480, 270, 10, 600, 2377, 24000, (1001,)*95)
COLOR = Clip('colors', 1, 150, 150, 8, 30, 5, 30, (1,)*5)
BOUNDARY = Clip('split', 1, 128, 64, 8, 30, 2, 30, (1, 1))
VFR = Clip('vfr', 1, 64, 64, 8, 90000, 750, 90000, (100, 250, 400))


def header(stream):
    line = stream.readline(128)
    check(line.endswith(b'\n'), 'missing frame header')
    return tuple(map(int, line.split()))


def frames(payload, clip, *, avif=False, partial=False):
    stream = BytesIO(payload)
    expected = (clip.count, clip.scale, sum(clip.durations)) if avif else clip.header
    check(header(stream) == expected, f'{clip.name}: track metadata')
    w, h, d = clip.width, clip.height, clip.depth
    length = (w*h + 2*((w+1)//2)*((h+1)//2)) * (1 if d == 8 else 2)
    for i in range(1 if partial else clip.count):
        check(header(stream) == (sum(clip.durations[:i]), clip.durations[i], w, h, d, 1),
              f'{clip.name} frame {i}: PTS, duration, dimensions, depth or sampling')
        pixels = stream.read(length)
        check(len(pixels) == length, f'{clip.name} frame {i}: short planes')
        yield pixels
    check(not stream.read(1), f'{clip.name}: unexpected extra output')


def packets(payload, original, clip):
    stream, reference = BytesIO(payload), BytesIO(original)
    check(header(reference) == clip.header, 'libheif raw sample metadata')
    check(header(stream) == clip.header, 'sample index metadata')
    count, duration, size = header(stream)
    check((count, duration) == (clip.count, sum(clip.durations)), 'sample timeline')
    check(size >= 4 and len(stream.read(size)) == size, 'missing av1C')
    for i in range(count):
        pts, delta, sync, size = header(stream)
        check((pts, delta, sync) == (sum(clip.durations[:i]), clip.durations[i], int(i == 0)), f'sample {i}')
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
    check(len(files) == 11, 'expected eleven avis paths')
    rust, original = (work/'bin'/('official-'+name) for name in ('rust', 'original'))
    rows, tracks = [], {}

    def read(path, mode, error=None):
        command = [original, '--sequence'] if mode == 'libheif' else [rust, '--sequence', str(mode)]
        p = official.invoke(command, path)
        check(p.returncode == int(error is not None) and (not error or error in p.stderr),
              f'{path.name} {mode}: {p.stderr[:180]!r}')
        return p.stdout

    def compare(path, clip, reference=None):
        p = subprocess.run([reader, 'sequence', path], capture_output=True, timeout=90)
        check(p.returncode == 0, f'libavif {path.name}: {p.stderr[:180]!r}')
        if reference is None:
            reference = list(frames(p.stdout, clip, avif=True))
        else:
            check(list(frames(p.stdout, clip, avif=True)) == reference, 'libavif variants differ')
        del p

        def equal(payload, label, partial=False):
            expected = reference[:1] if partial else reference
            actual = frames(payload, clip, partial=partial)
            for i, (result, target) in enumerate(zip(actual, expected, strict=True)):
                check(result == target, f'{path.name} {label}: pixel difference at frame {i}')

        if path == files[ANDROID]:
            check(not read(path, 'libheif', b"No 'pitm' box"), 'unexpected libheif output')
        else:
            equal(read(path, 'libheif'), 'libheif')
        for threads in (1, 4):
            if path == files[SPLIT]:
                equal(read(path, threads, b'picture spanning samples'), threads, partial=True)
            else:
                equal(read(path, threads), threads)
        return reference

    for case, clip in [(NETFLIX, CHIMERA), (COLORS, COLOR)]:
        raw = read(files[case], 'packets')
        reference = compare(files[case], clip)
        tracks[case] = ('same', clip.count, clip.count, clip.count)
        if case == NETFLIX:
            # Compare config, sync flags, sizes, timing and the full compressed
            # bytes before treating the two files as one timeline.
            check(raw == read(files[ANDROID], 'packets'), 'Chimera tracks differ')
            compare(files[ANDROID], clip, reference)
            tracks[ANDROID] = ('same', clip.count, 'no-pitm', clip.count)
        original_raw = official.invoke([original, '--packets'], files[case])
        check(original_raw.returncode == 0, f'raw sample API: {original_raw.stderr!r}')
        parsed = packets(raw, original_raw.stdout, clip)
        for row, pixels in zip(parsed, reference, strict=True):
            rows.append(dict(**row, width=clip.width, height=clip.height, bits=clip.depth,
                             sampling='420', yuv_sha256=sha256(pixels).hexdigest()))
    compare(files[SPLIT], BOUNDARY)
    tracks[SPLIT] = ('split-picture', 1, BOUNDARY.count, BOUNDARY.count)
    for case in files.keys() - tracks.keys():
        check(not read(files[case], 'packets', b'multiple sequence tracks'), 'unexpected track selection')
        tracks[case] = ('multiple-tracks', 0, '', '')
    # The synthetic file has its own denominator. Verify all three frames
    # and both EOFs without adding an unofficial path to the inventory.
    with TemporaryDirectory() as tmp:
        test_file = Path(tmp)/'vfr.avif'
        with test_file.open('wb') as dst:
            subprocess.run([original, '--vfr'], stdout=dst, timeout=90, check=True)
        compare(test_file, VFR)
    return rows, [dict(repository=k[0], path=k[1], result=result, rust_frames=rust_count,
                       libheif_frames=heif_count, libavif_frames=avif_count)
                  for k, (result, rust_count, heif_count, avif_count) in sorted(tracks.items())]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=DEFAULT)
    parser.add_argument('--data', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True, help='directory for both CSV files')
    parser.add_argument('--archive', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    check(sys.byteorder == 'little', 'little-endian host required')
    manifest = json.loads(official.MANIFEST.read_text())
    with TemporaryDirectory() as tmp:
        reader = selection.build(Path(tmp), args.archive, manifest['libavif']['rev'])
        frames_out, tracks_out = exercise(args.data, args.work, reader)
    args.output.mkdir(parents=True, exist_ok=True)
    for ref, result in [(FRAMES, frames_out), (TRACKS, tracks_out)]:
        output = args.output/ref.name
        check(output.resolve() != ref.resolve(), 'choose a separate output directory')
        write(output, result)
        if args.check:
            check(output.read_bytes() == ref.read_bytes(), ref.name + ' changed')
    print('95 Chimera frames on both paths and 5 colors frames match, 8 boundary cases and libheif VFR checked')


if __name__ == '__main__':
    main()
