#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-read pict, vide, URI metadata, references and individual packets."""
import argparse
import csv
import hashlib
import io
from itertools import product
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from interop import ROOT, frames, require, run

BASELINE = ROOT / 'docs/sequence-tracks.csv'
URI = b'urn:example:heif:telemetry'
DT = (40, 20, 17, 43, 25, 35)
META = [(80, b'a\x00b'), (160, b'\x00\xff\x01\x00'), (120, b'12345')]
HANDLERS = ('pict', 'vide', 'pict+vide', 'vide+pict')


def source(bits, i):
    # Give the tracks distinct native pixels, not just distinct track IDs.
    raw = frames(bits, 0, DT)
    n = len(raw)//6
    chunks = [raw[j:j+n] for j in range(0, len(raw), n)]
    return chunks[::-1] if i else chunks


def fourcc(s):
    return int(s).to_bytes(4, 'big').decode('ascii')


def inventory(raw, handlers, tag, remux, reader):
    f = io.BytesIO(raw)
    mid = len(handlers)+1
    header = [1000, 180, 17, 2] if remux else [1000, 180, 1, mid]
    require(list(map(int, f.readline().split())) == header, 'movie clock or default')
    tracks, refs, packets = {}, [], {}
    while line := f.readline():
        kind, key, *args = line.split()
        key = int(key)
        if kind == b't':
            require(key not in tracks, 'duplicate ID')
            tracks[key] = (fourcc(args[0]), int(args[1]), fourcc(args[2]), args[3:])
            packets[key] = []
        elif kind == b'r':
            refs.append((key, fourcc(args[0]), int(args[1])))
        else:
            require(kind == b's', 'unexpected record')
            dt, n = map(int, args)
            data = f.read(n)
            require(len(data) == n and n > 0, 'short packet')
            packets[key].append((dt, data))
    if remux:
        require(not refs and tracks == {k: ('vide', 1000, tag, []) for k in (17, 9)},
                'FFmpeg remux track IDs')
        if reader == 'rust':
            require(list(tracks) == [17, 9], 'Rust file order')
        return packets
    expected = {k: (h, 1000, tag, []) for k, h in enumerate(handlers, 1)}
    expected[mid] = ('meta', 2000, 'urim', [URI])
    require(tracks == expected, f'track table {tracks}')
    require(sorted(refs) == [(1, 'xref', mid)]+[(mid, 'cdsc', k) for k in range(1, mid)],
            f'reference table {refs}')
    require(packets[mid] == META, 'metadata bytes or sample deltas')
    for k in range(1, mid):
        require([dt for dt, _ in packets[k]] == list(DT if k == 1 else DT[::-1]),
                f'track {k} sample deltas')
    return packets


def probe(path, packets, tag):
    entries = ('packet=stream_index,pts,dts,duration,size,data_hash:'
               'stream=index,id,time_base,codec_tag_string,nb_frames,duration_ts')
    data = json.loads(run(Path('ffprobe'), '-v', 'error', '-show_streams', '-show_packets',
                          '-show_entries', entries, '-show_data_hash', 'sha256',
                          '-of', 'json', path).stdout)
    streams = data['streams']
    require(len(streams) == len(packets), 'FFmpeg stream count')
    indices = {}
    for s in streams:
        k, ix = int(s['id'], 0), s['index']
        meta = k == len(packets)
        hz = 2000 if meta else 1000
        require(s['codec_tag_string'] == ('urim' if meta else tag)
                and s['time_base'] == f'1/{hz}' and s['duration_ts'] == (360 if meta else 180)
                and k not in indices, 'FFmpeg stream type, clock or ID')
        indices[k] = ix
        actual = [p for p in data['packets'] if p['stream_index'] == ix]
        require(len(actual) == int(s['nb_frames']) == len(packets[k]), 'packet count')
        elapsed = 0
        for p, (dt, sample) in zip(actual, packets[k]):
            require(p['pts'] == p['dts'] == elapsed and p['duration'] == dt
                    and int(p['size']) == len(sample)
                    and p['data_hash'] == 'SHA256:'+hashlib.sha256(sample).hexdigest(),
                    f'FFmpeg packet {k} at {elapsed}')
            elapsed += dt
    return indices


def check(work, root, fmt, writer, bits, layout):
    handlers = HANDLERS[layout].split('+')
    pictures = [source(bits, i) for i in range(len(handlers))]
    data = b''.join(b''.join(track) for track in pictures)
    data += b''.join(struct.pack('<I', dt)+payload for dt, payload in META)
    remux = writer == 'ffmpeg'
    path = root/f'{writer}-{bits}-{layout}.{fmt}'
    tag = 'av01' if fmt == 'avif' else 'hvc1'
    if remux:
        # Reverse stream order and use nonmonotonic track IDs, different
        # from the zero-based stream indices. Do not carry over URI data.
        original = root/f'rust-{bits}-{layout}.{fmt}'
        path = root/f'{fmt}-{bits}.mp4'
        run(Path('ffmpeg'), '-nostdin', '-v', 'error', '-xerror', '-i', original,
            '-map', '0:v:1', '-map', '0:v:0', '-c', 'copy', '-use_stream_ids_as_track_ids', 1,
            '-streamid', '0:17', '-streamid', '1:9', '-disposition:v:0', 'default',
            '-disposition:v:1', 'default', '-video_track_timescale', 1000, path)
        handlers = ['vide', 'vide']
    else:
        run(work/writer, 'tracks-write', fmt, path, bits, layout, 0, data=data)
    raw = [inventory(run(work/reader, 'tracks-read', fmt, path, 0).stdout, handlers, tag, remux, reader)
           for reader in ('rust', 'reference')]
    require(raw[0] == raw[1], 'libheif/Rust raw packets')
    indices = probe(path, raw[0], tag)
    ids = [9, 17] if remux else list(range(1, len(handlers)+1))
    for k, track in zip(ids, pictures, strict=True):
        for reader, threads in product(('rust', 'reference'), (1, 4)):
            # A non-looping elst yields 0 (play once) in heif_sequences.h.
            plays = 0 if remux and reader == 'reference' else 1
            expected = f'64 64 1000 1000 {plays}\n'.encode()+b''.join(track)
            actual = run(work/reader, 'tracks-decode', fmt, path, bits, k, threads).stdout
            require(actual == expected, f'{path.name} {reader} track {k} decode')
        pixels = run(Path('ffmpeg'), '-nostdin', '-v', 'error', '-xerror', '-threads', 1,
                     '-i', path, '-map', f'0:{indices[k]}', '-fps_mode', 'passthrough',
                     '-c:v', 'rawvideo', '-threads:v', 1, '-f', 'rawvideo', '-').stdout
        require(pixels == b''.join(chunk[4:] for chunk in track), f'{path.name} FFmpeg track {k}')
    n = len(handlers)*6
    return [fmt, 'libheif' if writer == 'reference' else writer, bits, '+'.join(handlers),
            len(raw[0]), 0 if remux else len(handlers)+1, n, 0 if remux else len(META),
            '1 4', n*4, 0 if remux else 1, 1, 'exact', 'exact', 'exact']


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--work', type=Path, default=ROOT/'target/sequence-interop')
    ap.add_argument('--check', action='store_true')
    args = ap.parse_args()
    output = io.StringIO()
    table = csv.writer(output, lineterminator='\n')
    table.writerow('codec writer bits handlers tracks references frames uri_samples threads rust_seeks '
                   'libheif_repetitions rust_plays libheif_rust_directory all_packets_and_timing all_native_yuv'.split())
    with TemporaryDirectory(dir=args.work) as tmp:
        for case in product(('heic', 'avif'), ('rust', 'reference'), (8, 10, 12), range(4)):
            print(*case, flush=True)
            table.writerow(check(args.work, Path(tmp), *case))
        for fmt, bits in product(('heic', 'avif'), (8, 10, 12)):
            table.writerow(check(args.work, Path(tmp), fmt, 'ffmpeg', bits, 2))
    data = output.getvalue().encode()
    if args.check:
        require(BASELINE.read_bytes() == data, 'multi-track results changed')
    (args.work/BASELINE.name).write_bytes(data)


if __name__ == '__main__':
    main()
