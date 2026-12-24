#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare independent cropped gain textures and HDR to libheif + scalar compositors."""
import argparse
import os
from pathlib import Path
from struct import pack, pack_into, unpack_from
import subprocess
import sys
from tempfile import TemporaryDirectory

from check import ROOT, WORK, require, run
from native import MIRROR, ROTATE, atom, clap, save

RUST = WORK/'debug/gain-crop'
XMP = (b'<x:xmpmeta xmlns:x="adobe:ns:meta/">'
       b'<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
       b'<rdf:Description xmlns:HDRGainMap="http://ns.apple.com/HDRGainMap/1.0/">'
       b'<HDRGainMap:HDRGainMapVersion>131072</HDRGainMap:HDRGainMapVersion>'
       b'<HDRGainMap:HDRGainMapHeadroom>4</HDRGainMap:HDRGainMapHeadroom>'
       b'</rdf:Description></rdf:RDF></x:xmpmeta>')


def boxes(data):
    pos = 0
    while pos < len(data):
        size, tag = unpack_from('>I4s', data, pos)
        require(8 <= size <= len(data)-pos, 'fixture box size')
        yield tag, data[pos+8:pos+size]
        pos += size


def apple_items(top, meta, packets, ids, graph):
    """Replace the tone map with XMP and attach an Apple gain auxiliary.

    Keep the original base grid and its coded input. Each extra gain node
    leaves the native 128×96 raster unchanged. Only the gain root receives
    auxC, cdsc and the ordered display transforms.
    """
    top[b'ftyp'] = top[b'ftyp'].removesuffix(b'tmap')
    items = list(boxes(meta[b'iinf'][6:]))
    items[3] = b'infe', items[3][1][:8]+b'mime\0application/rdf+xml\0\0'
    packets[3], ids[3] = XMP, None
    refs = [(b'dimg', 1, 2), (b'auxl', 3, 1), (b'cdsc', 4, 3)]
    if graph != 'coded':
        # Move the Y8 packet to a hidden leaf. The grid descriptor is the
        # same as the primary's 1×1 descriptor. An identity has no extent.
        kinds = [name.encode() for name in graph.split('-')]+[b'hvc1']
        keys = [3, *range(5, 4+len(kinds))]
        leaf, props = packets[2], ids[2]
        for key, kind in zip(keys, kinds):
            payload = pack('>IHH4sB', 0x02000001, key, 0, kind, 0)
            desc = {b'grid': packets[0], b'iden': None, b'hvc1': leaf}[kind]
            if key == 3:
                items[2], packets[2], ids[2] = (b'infe', payload), desc, props[:3]
            else:
                items.append((b'infe', payload))
                packets.append(desc)
                ids.append(props if kind == b'hvc1' else props[:3])
        refs.extend((b'dimg', a, b) for a, b in zip(keys, keys[1:]))
    meta[b'iinf'] = pack('>IH', 0, len(items))+b''.join(atom(*p) for p in items)
    meta[b'iref'] = bytes(4)+b''.join(
        atom(kind, pack('>HHH', src, 1, dst)) for kind, src, dst in refs)


def edit(folder, codec, transfer, layout, transforms, graph):
    """Edit only this worker's canonical 16-bit-ID files, before any decoding."""
    apple = transfer == 'apple'
    tag = 'sdr-y8' if apple else f'{transfer}-{layout}'
    data = (folder/(tag+'.heif')).read_bytes()
    top = dict(boxes(data))
    meta = dict(boxes(top[b'meta'][4:]))
    props = dict(boxes(meta[b'iprp']))
    fields = list(boxes(props[b'ipco']))
    iloc = meta[b'iloc']
    associations = props[b'ipma']
    count = unpack_from('>I', associations, 4)[0]
    require(iloc[:6] == bytes(4)+b'\x44\0' and len(iloc) == 8+14*count, 'fixture iloc')
    packets, ids = [], []
    pos = 8
    for i in range(count):
        key, length = unpack_from('>HB', associations, pos)
        require(key == i+1, 'ordered item IDs')
        ids.append(associations[pos+3:pos+3+length])
        pos += 3+length
        off, size = unpack_from('>II', iloc, 14+14*i)
        packets.append(data[off:off+size])
    gain = 2 if codec == 'heic' else 1
    if apple:
        apple_items(top, meta, packets, ids, graph)
        transforms = ((b'auxC', bytes(4)+b'urn:com:apple:photo:2020:aux:hdrgainmap\0'), *transforms)
    if layout == 'rgb10':
        # Both inputs are 10-bit 4:4:4 with the same sequence config. Keep the
        # alternate rendition and replace the placeholders, not just pixi.
        config = (folder/'base.av1C').read_bytes()
        require(config == (folder/'gain.av1C').read_bytes(), '10-bit av1C')
        packets[:2] = [(folder/(part+'.packet')).read_bytes() for part in ('base', 'gain')]
        for i, (kind, payload) in enumerate(fields):
            if kind == b'av1C':
                fields[i] = kind, config
            elif kind == b'pixi' and payload == bytes(4)+b'\x03\x08\x08\x08':
                fields[i] = kind, bytes(4)+b'\x03\x0a\x0a\x0a'
    for prop in transforms:
        fields.append(prop)
        ids[gain] += bytes([128 | len(fields)])
    entries = [pack('>HB', i, len(a))+a for i, a in enumerate(ids, 1) if a is not None]
    ipma = pack('>II', 0, len(entries))+b''.join(entries)
    meta[b'iprp'] = atom(b'ipco', b''.join(atom(*p) for p in fields))+atom(b'ipma', ipma)

    def header():
        return atom(b'ftyp', top[b'ftyp'])+atom(b'meta', bytes(4)+b''.join(
            atom(k, v) for k, v in meta.items()))

    located = [(i, p) for i, p in enumerate(packets, 1) if p is not None]
    iloc = bytearray(iloc[:6]+pack('>H', len(located))+bytes(14*len(located)))
    meta[b'iloc'] = iloc
    offset = len(header())+8
    for i, (key, packet) in enumerate(located):
        pack_into('>HHHII', iloc, 8+14*i, key, 0, 1, offset, len(packet))
        offset += len(packet)
    return header()+atom(b'mdat', b''.join(packet for _, packet in located))


def cases(codec):
    variants = [(transfer, layout) for transfer in ('sdr', 'pq', 'hlg') for layout in ('y8', 'rgb8')]
    variants.extend([('sdr', '420'), ('sdr', '422')])
    variants.append(('apple', 'y8') if codec == 'heic' else ('sdr10', 'rgb10'))
    for transfer, layout in variants:
        # All textures are coded at 128×96. Non-centred apertures distinguish
        # each ordering even when the resulting aspect ratio is the same.
        yield transfer, layout, (clap(64, 48, -29, -19),), (64, 48)
        yield transfer, layout, (clap(48, 64, -29, -7), ROTATE), (64, 48)
        yield transfer, layout, (ROTATE, clap(64, 48, -9, -27), MIRROR), (64, 48)
        yield transfer, layout, ((b'imir', b'\0'), (b'irot', b'\x03'), clap(64, 48, -11, -21)), (64, 48)
        if layout in ('rgb8', '420', '422'):
            yield transfer, layout, (ROTATE, clap(60, 45, -22, -57, 2), MIRROR), (60, 45)


def verify(folder, codec, transfer, layout, ops, size, graph):
    path = folder/'image.heif'
    path.write_bytes(edit(folder, codec, transfer, layout, ops, graph))
    rust = list(map(int, run(folder, [RUST, 'verify', codec, transfer, layout])))
    apple, alpha = transfer == 'apple', transfer == 'hlg'
    w, h = (64, 48) if layout == 'rgb10' else (128, 96)
    channels = 1 if layout == 'y8' else 3
    require(rust == [*size, w, h]*2, 'Rust gain and base dimensions')
    name = 'decode-apple' if apple else 'decode-heic' if codec == 'heic' else 'decode-original'
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = os.pathsep.join(filter(None, (
        str(ROOT/'target/libheif-bench/install/lib'), env.get('LD_LIBRARY_PATH'))))

    def original(mode):
        with path.open('rb') as src:
            result = subprocess.run([WORK/'bin'/name, str(threads), mode], stdin=src,
                                    env=env, capture_output=True, timeout=60)
        require(result.returncode == 0, result.stderr.decode(errors='replace'))
        return result.stdout, list(map(float, result.stderr.split()))

    previous = None
    for threads in (1, 4):
        n = size[0]*size[1]*channels*(2 if layout == 'rgb10' else 1)
        if alpha:
            # The alpha oracle emits the texture, native Y10 and RGBA16.
            raw, info = original('display-verify-alpha')
            require(info[:5] == [w, h, *size, channels] and info[-3:] == [10, 12, 0], 'mask layout')
            gain, hdr = raw[:n], raw[n+w*h*2:]
        else:
            gain, info = original('map')
            require(info[:2] == list(size), 'libheif gain dimensions')
            hdr, _ = original('hdr' if apple else 'display-hdr')
        require(len(gain) == n and gain == (folder/f'map-{threads}.rust').read_bytes(), 'gain samples')
        require(len(hdr) == w*h*(8 if alpha else 6), 'linear output size')
        require(hdr == (folder/f'hdr-{threads}.rust').read_bytes(), 'HDR pixels')
        require(previous is None or previous == (gain, hdr), 'thread-dependent output')
        previous = gain, hdr
    return dict(codec=codec, metadata='Apple' if apple else 'ISO',
                transfer=transfer if transfer in ('pq', 'hlg') else 'sdr',
                base_bits=8 if transfer in ('sdr', 'apple') else 10,
                base_width=w, base_height=h, alpha_bits=12 if alpha else '', gain=layout, graph=graph,
                gain_bits=10 if layout == 'rgb10' else 8, gain_channels=channels,
                gain_width=size[0], gain_height=size[1], order='-'.join(op.decode() for op, _ in ops),
                output='RGBA16' if alpha else 'RGB16', gain_equal=True, hdr_equal=True,
                threads_1_4_equal=True)


def suite():
    for codec in ('heic', 'avif'):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            run(folder, [RUST, 'write', codec])
            for case in cases(codec):
                graphs = ('coded', 'iden', 'grid-iden', 'iden-grid') if case[0] == 'apple' else ('coded',)
                for graph in graphs:
                    try:
                        yield verify(folder, codec, *case, graph)
                    except Exception as exc:
                        raise ValueError((codec, graph, *case)) from exc


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    require(sys.byteorder == 'little', 'little-endian reference required')
    rows = list(suite())
    require(len(rows) == 94, 'cropped gain coverage')
    save(args.output, rows)
    print('94 cropped gain maps (82 coded, 12 derived), 188 HDR comparisons matched')


if __name__ == '__main__':
    main()
