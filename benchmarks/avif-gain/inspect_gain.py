# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent structural checks limited to this benchmark's 2×2 AVIF files."""
import struct


def boxes(data):
    while data:
        size = int.from_bytes(data[:4], 'big')
        assert 8 <= size <= len(data)
        yield data[4:8].decode('ascii'), data[8:size]
        data = data[size:]


class Reader:
    def __init__(self, data):
        self.data = data

    def read(self, count):
        assert len(self.data) >= count
        value, self.data = self.data[:count], self.data[count:]
        return int.from_bytes(value, 'big')


def extract(buf, width, height, channels):
    top = dict(boxes(buf))
    ftyp = top['ftyp']
    brands = {ftyp[i:i+4] for i in range(8, len(ftyp), 4)}
    assert ftyp[:4] == b'avif' and {b'avif', b'mif1', b'tmap'} <= brands
    meta = dict(boxes(top['meta'][4:]))
    assert meta['pitm'] == struct.pack('>IH', 0, 1)
    loc = Reader(meta['iloc'])
    version = loc.read(1)
    assert version in (0, 1) and loc.read(3) == 0
    sizes, base_size = loc.read(1), loc.read(1)
    assert loc.read(2) == 7 and base_size & 15 == 0
    payload = {}
    for _ in range(7):
        item = loc.read(2)
        method = loc.read(2) if version else 0
        assert method in (0, 1) and loc.read(2) == 0
        base = loc.read(base_size >> 4)
        assert loc.read(2) == 1
        off = base + loc.read(sizes >> 4)
        length = loc.read(sizes & 15)
        source = buf if not method else meta['idat']
        payload[item] = source[off:off+length]
        assert len(payload[item]) == length > 0
    assert not loc.data and set(payload) == set(range(1, 8))
    assert payload[1] == struct.pack('>IHH', 0x101, width, height)
    assert payload[7][:6] == bytes([0]*5 + [0x40 if channels == 1 else 0xc0])
    assert len(payload[7]) == 22 + channels*40
    info = {int.from_bytes(e[4:6], 'big'): (e[3] & 1, e[8:12])
            for kind, e in boxes(meta['iinf'][6:]) if kind == 'infe'}
    assert info[1] == (0, b'grid') and info[7][1] == b'tmap'
    assert all(info[j] == (1, b'av01') for j in range(2, 6))
    assert info[6][1] == b'av01'
    # Check the raster order and base-before-gain order independently of the APIs.
    refs = {}
    for kind, edge in boxes(meta['iref'][4:]):
        if kind == 'dimg':
            cursor = Reader(edge)
            src = cursor.read(2)
            assert src not in refs
            refs[src] = [cursor.read(2) for _ in range(cursor.read(2))]
            assert not cursor.data
    assert refs == {1: [2, 3, 4, 5], 7: [1, 6]}
    # The libheif reference uses a generic hidden tmap; Rust signals a
    # visible tone-mapped alternative followed by the SDR fallback.
    altr = 'grpl' in meta
    if altr:
        assert list(boxes(meta['grpl'])) == [('altr', struct.pack('>5I', 0, 8, 2, 7, 1))]
    props = dict(boxes(meta['iprp']))
    ipco = [None, *boxes(props['ipco'])]
    assoc = Reader(props['ipma'])
    assert assoc.read(4) == 0 and assoc.read(4) == 7
    configs = {}
    for item in range(1, 8):
        assert assoc.read(2) == item
        fields = dict(ipco[assoc.read(1) & 127] for _ in range(assoc.read(1)))
        assert fields['colr'] == b'nclx' + bytes([0, 1, 0, 13, 0, 6, 128])
        coded = 2 <= item <= 6
        scale = 2 if coded else 1
        assert fields['ispe'] == struct.pack('>III', 0, width//scale, height//scale)
        mono = item == 6 and channels == 1
        if item != 7 or 'pixi' in fields:
            n = 1 if mono else 3
            assert fields['pixi'] == bytes([0]*4 + [n] + [8]*n)
        if coded:
            config = fields['av1C']
            assert len(config) == 4 and config[0] == 0x81 and config[1] < 32
            assert config[2:] == bytes([0x1c if mono else 0x0c, 0])
            configs[item] = config
    assert not assoc.data
    return info, payload, configs, altr
