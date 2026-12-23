#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Transcode two specific libavif PQ fixtures to local 8- or 10-bit HEIC controls.

Requires FFmpeg with AV1 decoding, both AVIF streams and libx265. Use only
for correctness checks. These are derived files, not native HEIC captures.
Pass --keep-10-bit for a lossless transcode preserving the source PQ depth.
"""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
from struct import pack, unpack_from, iter_unpack
import subprocess
from tempfile import TemporaryDirectory


def box(kind, *parts):
    return pack('>I4s', 8+sum(map(len, parts)), kind) + b''.join(parts)


def convert(source, stream, width, height, directory, keep_10_bit=False):
    # Preserve the PQ signal. There is no tone mapping or colour conversion.
    base = stream == 0
    ff = ['ffmpeg', '-nostdin', '-v', 'error', '-threads', '1']
    raw = subprocess.check_output([*ff, '-i', str(source.resolve()), '-map', f'0:{stream}',
                                   '-frames:v', '1', '-threads', '1', '-pix_fmt',
                                   'yuv444p10le' if base else 'yuv444p', '-f', 'rawvideo', '-'])
    preserve = base and keep_10_bit
    if base and not preserve:
        raw = bytes((v*255+511)//1023 for v, in iter_unpack('<H', raw))
    if len(raw) != width*height*(6 if preserve else 3):
        raise ValueError('unexpected raw frame size')
    path = directory/f'{stream}.mp4'
    vui = 'colorprim=1:transfer=16' if base else 'colorprim=2:transfer=2'
    params = f'lossless=1:pools=none:frame-threads=1:log-level=error:range=full:colormatrix=6:{vui}'
    pixel_format = 'yuv444p10le' if preserve else 'yuv444p'
    subprocess.run([*ff, '-f', 'rawvideo', '-pix_fmt', pixel_format, '-s', f'{width}x{height}',
                    '-i', '-', '-frames:v', '1', '-c:v', 'libx265', '-tag:v', 'hvc1',
                    '-x265-params', params, str(path)], input=raw, check=True)
    # Only parse our own single-access-unit MP4. Omit the encoder's
    # informational SEI from hvcC, retaining VPS, SPS and PPS.
    mp4 = path.read_bytes()
    def payload(name):
        start = mp4.index(name)-4
        length, = unpack_from('>I', mp4, start)
        if not 8 < length <= len(mp4)-start:
            raise ValueError('unexpected MP4 box')
        return mp4[start+8:start+length]
    config = payload(b'hvcC')
    entries = {}
    offset = 23
    for _ in range(config[22]):
        start = offset
        kind, count = unpack_from('>BH', config, start)
        offset += 3
        for _ in range(count):
            offset += 2 + unpack_from('>H', config, offset)[0]
        entries[kind & 63] = config[start:offset]
    if offset != len(config):
        raise ValueError('unexpected hvcC length')
    config = config[:22] + bytes([3]) + b''.join(entries[k] for k in (32,33,34))
    return payload(b'mdat'), config


def make(source, directory, keep_10_bit=False):
    props = json.loads(subprocess.check_output(['ffprobe','-v','error','-show_streams','-of','json',
                                                 str(source.resolve())]))['streams']
    if len(props) != 2:
        raise ValueError('FFmpeg must expose both AVIF streams')
    dims = [(s['width'], s['height']) for s in props]
    if (dims[0] != (400,300) or dims[1] not in ((200,150),(400,300))
            or [s['pix_fmt'] for s in props] != ['yuv444p10le','yuv444p']
            or props[0].get('color_transfer') != 'smpte2084'
            or props[0].get('color_primaries') != 'bt709'
            or any(s['codec_name']!='av1' or s['color_range']!='pc'
                   or s['color_space']!='smpte170m' for s in props)):
        raise ValueError('expected a full-range Seine HDR AVIF fixture')
    data = source.read_bytes()
    fields = data[-142:]
    nclx = [box(b'colr', b'nclx', pack('>HHHB', prim, trc, 6, 128))
            for prim,trc in ((1,16),(1,13),(2,2))]
    if (not fields.startswith(bytes(5)+b'\x80'+pack('>IIII',13,10,0,1))
            or pack('>HHHII',2,0,1,len(data)-142,142) not in data[:640]
            or any(p not in data[:640] for p in nclx)):
        raise ValueError('unexpected tmap or colour description')
    base, main_config = convert(source,0,*dims[0],directory,keep_10_bit)
    gain, map_config = convert(source,1,*dims[1],directory)
    zero = bytes(4)
    properties = [box(b'ispe', zero, pack('>II',*d)) for d in dims]
    properties += [*nclx,box(b'hvcC',main_config),box(b'hvcC',map_config),
                   box(b'pixi',zero,bytes([3,8,8,8]))]
    if keep_10_bit:
        properties.append(box(b'pixi',zero,bytes([3,10,10,10])))
    pixi = len(properties)
    items = [(b'grid', zero+pack('>HH', *dims[0]), [1,3,pixi]),
             (b'hvc1',base,[1,3,134,pixi]), (b'hvc1',gain,[2,5,135,8]),
             (b'tmap',fields,[1,4])]
    iinf = zero + pack('>H',len(items))
    ipma = zero + pack('>I',len(items))
    iloc = pack('>IHH',1<<24,0x4400,len(items))
    idat = b''
    for i,(kind,payload,refs) in enumerate(items,1):
        iinf += box(b'infe',pack('>IHH4sB',2<<24 | (i!=1),i,0,kind,0))
        ipma += pack('>HB',i,len(refs)) + bytes(refs)
        iloc += pack('>HHHHII',i,1,0,1,len(idat),len(payload))
        idat += payload
    meta = box(b'meta',zero,box(b'hdlr',bytes(8),b'pict',bytes(13)),
               box(b'pitm',zero,pack('>H',1)),box(b'iinf',iinf),box(b'iloc',iloc),
               box(b'iref',zero,box(b'dimg',pack('>HHH',1,1,2)),box(b'dimg',pack('>HHHH',4,2,1,3))),
               box(b'iprp',box(b'ipco',*properties),box(b'ipma',ipma)),box(b'idat',idat))
    return box(b'ftyp',b'heic',zero,b'mif1heic')+meta


if __name__ == '__main__':
    parser=ArgumentParser(description=__doc__)
    parser.add_argument('--keep-10-bit', action='store_true')
    parser.add_argument('input',type=Path)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    os.umask(0o077)
    with TemporaryDirectory() as tmp:
        result=make(args.input,Path(tmp),args.keep_10_bit)
    with args.output.open('xb') as dest:
        dest.write(result)
