# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent structural checks restricted to this benchmark's 2x2 outputs."""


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


def extract(buf):
    top = dict(boxes(buf))
    assert b'tmap' in top['ftyp']
    meta = dict(boxes(top['meta'][4:]))
    loc = Reader(meta['iloc'])
    version = loc.read(1)
    assert version in (0, 1) and loc.read(3) == 0
    sizes, base_size = loc.read(1), loc.read(1)
    assert loc.read(2) == 7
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
        assert len(payload[item]) == length
    assert not loc.data
    info = {int.from_bytes(e[4:6], 'big'): (e[3] & 1, e[8:12])
            for kind, e in boxes(meta['iinf'][6:]) if kind == 'infe'}
    assert info[1] == (0, b'grid') and info[7] == (1, b'tmap')
    assert all(info[j] == (1, b'hvc1') for j in (2, 3, 4, 5))
    assert info[6][1] == b'hvc1' and payload[1][:4] == bytes([0, 0, 1, 1])
    # Verify association order, independently of the decoder APIs.
    refs = {}
    for kind, edge in boxes(meta['iref'][4:]):
        if kind == 'dimg':
            cursor = Reader(edge)
            src = cursor.read(2)
            refs[src] = [cursor.read(2) for _ in range(cursor.read(2))]
            assert not cursor.data
    assert refs == {1: [2, 3, 4, 5], 7: [1, 6]}
    props = dict(boxes(meta['iprp']))
    ipco = [None, *boxes(props['ipco'])]
    assoc = Reader(props['ipma'])
    assert assoc.read(4) == 0 and assoc.read(4) == 7
    values = {}
    for _ in range(7):
        item = assoc.read(2)
        values[item] = dict(ipco[assoc.read(1) & 127] for _ in range(assoc.read(1)))
        assert values[item]['colr'] == b'nclx' + bytes([0, 1, 0, 13, 0, 6, 128])
    assert not assoc.data
    return info, payload, values
