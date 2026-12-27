#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise caller-supplied audio entries against matching FFmpeg muxers.

All media is temporary. Regenerate the CSV with python3 benchmarks/sequence/p141-audio.py.
Use --check to compare with the pinned FFmpeg build's results in docs/.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from interop import ROOT, require
from profiles import save

FIELDS = ('ffmpeg codec mode reference rate channels packets priming_ticks '
          'ffprobe_duration_ts decoded_pcm_frames pcm_bytes pcm_sha256 '
          'packet_data_and_timing pcm_bytes_match')
ENTRIES = ('stream=codec_name,sample_rate,channels,duration_ts,time_base:'
           'packet=dts,pts,duration,flags,data_hash,size:'
           'packet_side_data=side_data_type,skip_samples,discard_padding')
RATE = 48_000
FRAMES = 9600


def run(folder, *args):
    return subprocess.check_output(args, cwd=folder, stdin=subprocess.DEVNULL, timeout=180)


def ffmpeg(folder, *args):
    return run(folder, 'ffmpeg', '-v', 'error', '-xerror', *args)


def build(work):
    env = dict(os.environ, CARGO_INCREMENTAL='0', CARGO_PROFILE_DEV_DEBUG='0')
    output = subprocess.check_output(
        ['cargo', 'build', '--locked', '--offline', '-p', 'heif-core',
         '--target-dir', work, '--message-format=json-render-diagnostics'],
        cwd=ROOT, env=env, timeout=600)
    lib, = [Path(name) for row in map(json.loads, output.splitlines())
            if row['reason'] == 'compiler-artifact' and row['target']['name'] == 'heif_core'
            for name in row['filenames'] if name.endswith('.rlib')]
    program = work / 'p141_audio'
    source = Path(__file__).resolve().with_suffix('.rs')
    run(ROOT, 'rustc', '--edition', '2024', '--crate-name', 'p141_audio',
        '-L', f'dependency={lib.parent}', '--extern', f'heif_core={lib}',
        source, '-o', program)
    return program


def measure(folder, mode, codec):
    file = f'{mode}-{codec}.mp4'
    result = json.loads(run(folder, 'ffprobe', '-v', 'error', '-select_streams', 'a:0',
                            '-show_data_hash', 'sha256', '-show_entries', ENTRIES, '-of', 'json', file))
    stream, = result['streams']
    require(stream['codec_name'] == codec and stream['channels'] == 1 and
            stream['sample_rate'] == str(RATE) and stream['time_base'] == f'1/{RATE}',
            f'{file}: unexpected stream {stream}')
    packets = result['packets']
    require(packets and all(p['data_hash'] for p in packets), f'{file}: missing packet data')
    pcm = ffmpeg(folder, '-i', file, '-map', '0:a:0', '-f', 's16le', '-')
    require(len(pcm) >= 2 * FRAMES, f'{file}: incomplete PCM output')
    return stream['duration_ts'], packets, pcm


def check_pcm(pcm, duration, packets):
    cuts = (0, 201, 412, 3009, 6200, FRAMES)
    require(duration == FRAMES and len(packets) == len(cuts) - 1, 'PCM duration or count')
    for start, end, packet in zip(cuts, cuts[1:], packets):
        payload = pcm[2 * start:2 * end]
        require(packet['dts'] == packet['pts'] == start and packet['duration'] == end - start
                and packet['data_hash'] == 'SHA256:' + sha256(payload).hexdigest(),
                f'PCM packet at {start} changed')


def exercise(folder, program):
    version = run(folder, 'ffmpeg', '-version').decode().split()[2]
    # Five isolated impulses exercise priming, boundaries and tail padding.
    source = bytearray(2 * FRAMES)
    for i, level in [(0, 21111), (1329, 14200), (4791, -28312), (8300, 18037), (9533, 8176)]:
        struct.pack_into('<h', source, 2 * i, level)
    (folder / 'source.s16le').write_bytes(source)
    references = {}
    for codec, encoder in [('aac', 'aac'), ('opus', 'libopus')]:
        file = f'source-{codec}.mp4'
        ffmpeg(folder, '-f', 's16le', '-ar', str(RATE), '-ac', '1', '-i', 'source.s16le',
               '-c:a', encoder, '-movie_timescale', str(RATE), file)
        ffmpeg(folder, '-i', file, '-c:a', 'copy', '-movflags', '+frag_keyframe+empty_moov+delay_moov',
               '-frag_duration', '50000', '-movie_timescale', str(RATE), f'reference-{codec}.mp4')
        # FFprobe reports untrimmed media duration on fragmented AAC and
        # Opus. Compare against the same kind of FFmpeg container.
        flat = measure(folder, 'source', codec)
        fragmented = measure(folder, 'reference', codec)
        require(flat[0] == FRAMES and flat[2] == fragmented[2], f'{codec} reference mismatch')
        references[codec] = flat, fragmented

    run(folder, program)
    for codec in ('pcm_s16le', 'aac', 'opus'):
        for mode in (('write', 'fragment') if codec == 'pcm_s16le' else ('write', 'copy', 'fragment')):
            duration, packets, decoded = measure(folder, mode, codec)
            if codec == 'pcm_s16le':
                reference = 'raw'
                check_pcm(source, duration, packets)
                expected = source
            else:
                fragment = mode == 'fragment'
                reference = 'ffmpeg-fragment' if fragment else 'ffmpeg-flat'
                ticks, data, expected = references[codec][fragment]
                require((duration, packets) == (ticks, data), f'{mode} {codec}: packet mismatch')
            require(decoded == expected, f'{mode} {codec}: decoded PCM mismatch')
            yield (version, codec, mode, reference, RATE, 1, len(packets), -packets[0]['dts'],
                   duration, len(decoded) // 2, len(decoded), sha256(decoded).hexdigest(),
                   'match', 'match')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, default=ROOT / 'target/p141/audio')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    program = build(work)
    with TemporaryDirectory(dir=work) as directory:
        save(work, 'p141-audio', FIELDS, exercise(Path(directory), program), args.check)
    print(work / 'p141-audio.csv')


if __name__ == '__main__':
    main()
