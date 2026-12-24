#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Create a synthetic three-track HEIC timeline with different clocks and GOPs."""
import argparse
import csv
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

from corpus import ROOT, WORK, require
from seek import check_seek, ffmpeg, numbers, run

BASELINE = ROOT/'docs/heic-seek-aux.csv'
N = 12
MATRIX = [65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30]


def words(*fields):
    return struct.pack('>'+str(len(fields))+'I', *fields)


def box(name, payload):
    return words(8+len(payload))+name+payload


def encode(root, track, gop):
    """Encode known planes and verify native decoded bytes with FFmpeg."""
    fmt = 'yuv420p10le' if track == 1 else 'gray'
    frames = []
    for i in range(N):
        if track == 1:
            frames.append(struct.pack('<H', 120+60*i)*256+struct.pack('<H', 512)*128)
        else:
            frames.append(bytes([20+12*i if track == 2 else 230-10*i])*256)
    # Exercise a CRA color restart together with two auxiliary IDRs at 6.
    params = (f'lossless=1:bframes=0:open-gop={int(track == 1)}:keyint={gop}:min-keyint={gop}:scenecut=0:'
              'repeat-headers=0:info=0:pools=none:frame-threads=1:log-level=error')
    config, units, packets = encode_stream(root, track, fmt, frames, params)
    require(len(packets) == N and [i for i, p in enumerate(packets) if 'K' in p['flags']]
            == list(range(0, N, gop)), 'unexpected x265 keyframes')
    require(all(len(p) >= 7 and int.from_bytes(p[:4], 'big') == len(p)-4 for p in units),
            'expected one length-prefixed NAL per frame')
    require(all((p[4] >> 1 == 21 if track == 1 and i else p[4] >> 1 in (19, 20))
                for i, p in enumerate(units) if i % gop == 0), 'unexpected CRA/IDR layout')
    return config, units, frames


def encode_stream(root, track, fmt, frames, params):
    raw = b''.join(frames)
    mp4 = root/f'{track}.mp4'
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-f', 'rawvideo', '-pix_fmt', fmt,
                    '-s', '16x16', '-r', '12', '-i', '-', '-frames:v', str(N), '-c:v', 'libx265',
                    '-threads', '1', '-x265-params', params, '-tag:v', 'hvc1', mp4],
                   input=raw, check=True, timeout=60)
    data = mp4.read_bytes()
    packets = json.loads(subprocess.check_output(
        ['ffprobe', '-v', 'error', '-of', 'json', '-show_packets', mp4], timeout=60))['packets']
    units = [data[int(q['pos']):int(q['pos'])+int(q['size'])] for q in packets]
    # Only use the configuration and unchanged packets from this local encode.
    start = data.index(b'hvcC', data.index(b'stsd'))-4
    config = data[start:start+int.from_bytes(data[start:start+4], 'big')]
    return config, units, packets


def visual(track, encoded, offset, sync, *, timing=b'', edits=b'', length=1000):
    scale = [1200, 2400, 600][track-1]
    config, packets, _ = encoded
    tkhd = box(b'tkhd', words(3, 0, 0, track, 0, length, 0, 0, 0, 0, *MATRIX, 16 << 16, 16 << 16))
    mdhd = box(b'mdhd', words(0, 0, 0, scale, scale, 0))
    handler = b'pict' if track == 1 else b'auxv'
    hdlr = box(b'hdlr', words(0, 0)+handler+bytes(13))
    desc = bytearray(78)
    desc[7] = desc[41] = 1
    desc[25] = desc[27] = 16
    desc[28:36] = words(72 << 16, 72 << 16)
    desc[75:] = bytes([24, 255, 255])
    desc.extend(config)
    ref = b''
    if track != 1:
        desc.extend(box(b'auxi', words(0)+f'urn:mpeg:hevc:2015:auxid:{track-1}\0'.encode()))
        ref = box(b'tref', box(b'auxl', words(1)))
    stbl = (box(b'stsd', words(0, 1)+box(b'hvc1', desc))
            + box(b'stts', words(0, 1, N, scale//N)) + timing
            + box(b'stsc', words(0, 1, 1, N, 1))
            + box(b'stss', words(0, len(sync), *(v+1 for v in sync)))
            + box(b'stsz', words(0, 0, N, *map(len, packets)))
            + box(b'stco', words(0, 1, offset)))
    dinf = box(b'dinf', box(b'dref', words(0, 1)+box(b'url ', words(1))))
    minf = box(b'minf', box(b'vmhd', words(1, 0, 0))+dinf+box(b'stbl', stbl))
    return box(b'trak', tkhd+edits+ref+box(b'mdia', mdhd+hdlr+minf))


def fixture(root, streams, case):
    ftyp = box(b'ftyp', b'msf1'+words(0)+b'msf1hevxiso8')
    movie = box(b'mvhd', words(0, 0, 0, 1000, 1000, 65536, 0, 0, 0, *MATRIX, *([0]*6), 4))
    syncs = [list(range(0, N, g)) for g in (2, 3, 6)]
    if case == 'false-sync':
        # Both color and depth are inter at sample 9. Add false
        # claims to both tables so they agree with the Alpha IDR.
        for j in (0, 2):
            syncs[j] = sorted(syncs[j]+[9])
    elif case == 'missing-sync':
        syncs[2] = [0]
    payload, tracks = b'', []
    for track, encoded in enumerate(streams, 1):
        tracks.append(visual(track, encoded, len(ftyp)+8+len(payload), syncs[track-1]))
        payload += b''.join(encoded[1])
    path = root/f'{case}.heics'
    path.write_bytes(ftyp+box(b'mdat', payload)+box(b'moov', movie+b''.join(reversed(tracks))))
    return path


def check_mux(path, streams, case):
    # The file orders depth, alpha, then color. Check the muxed track
    # IDs and linear output independently, even with faulty sync flags.
    info = json.loads(subprocess.check_output(
        ['ffprobe', '-v', 'error', '-of', 'json', '-show_streams', path], timeout=60))
    require(len(info['streams']) == 3, 'missing muxed track')
    for i, st in enumerate(info['streams']):
        track = 3-i
        fmt = 'yuv420p10le' if track == 1 else 'gray'
        require((int(st['id'], 0), st['time_base'], st['pix_fmt'], int(st['nb_frames'])) ==
                (track, f'1/{[600, 2400, 1200][i]}', fmt, N), 'muxed track layout')
        frames = streams[track-1][2]
        require(ffmpeg(path, i, fmt) == b''.join(frames), 'muxed FFmpeg linear pixels')
        if case == 'aligned':
            for j in range(N):
                require(ffmpeg(path, i, fmt, f'{j/N:.6f}') == b''.join(frames[j:j+2]),
                        f'FFmpeg seek to {j} on track {track}')


def compare(path, streams, case):
    check_mux(path, streams, case)
    expected = run(path, 1)
    require(expected == run(path, 4), 'thread disagreement')
    out = io.BytesIO(expected)
    require(numbers(out) == (1, 16, 16, 1000, 1000, 1200) and numbers(out) == (N, 0),
            'unexpected visual tracks or clocks')
    rows = []
    for step in range(N):
        i = N-1-step//2 if step % 2 == 0 else step//2
        start = 6 if i >= 6 and case != 'missing-sync' else 0
        declared = 9 if i >= 9 and case == 'false-sync' else start
        header = numbers(out)
        require(header[0] == i, 'unexpected order')
        check_seek(header, dict(pts=100*i, duration=100), declared, start)
        hashes = {}
        for name, (_, _, frames) in zip(('color', 'alpha', 'depth'), streams):
            plane = out.read(len(frames[i]))
            require(plane == frames[i], f'frame {i}: {name} differs from FFmpeg')
            hashes[name+'_sha256'] = sha256(plane).hexdigest()
        rows.append(dict(case=case, index=i, pts=i*100, duration=100, timescale=1200,
                         declared=declared, start=start, successor=i+1 if i+1 < N else 'eof',
                         threads_1_4_equal='True', **hashes))
    require(not out.read(1), 'extra frame')
    return sorted(rows, key=lambda r: r['index'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, default=WORK/'seek-aux.csv')
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    require(args.output.resolve() != BASELINE.resolve(), 'do not overwrite baseline')
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=args.output.parent) as tmp:
        root = Path(tmp)
        streams = [encode(root, t, gop) for t, gop in enumerate((2, 3, 6), 1)]
        rows = []
        for case in ('aligned', 'false-sync', 'missing-sync'):
            path = fixture(root, streams, case)
            rows.extend(compare(path, streams, case))
        file = root/'seek-aux.csv'
        with file.open('w', encoding='utf-8', newline='') as f:
            writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator='\n')
            writer.writeheader()
            writer.writerows(rows)
        if args.check:
            require(file.read_bytes() == BASELINE.read_bytes(), 'auxiliary seek results changed')
        file.replace(args.output)
    print(f'{len(rows)} three-track positions, {len(rows)*6} Rust seeks verified')


if __name__ == '__main__':
    main()
