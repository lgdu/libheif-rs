# SPDX-License-Identifier: LGPL-3.0-or-later
"""Small synthetic version-1 item directories for C compatibility probes."""

from struct import pack, unpack_from
from common import atom, check, SAMPLES


def boxes(data):
    while data:
        n, kind = unpack_from(">I4s", data)
        off = 8
        if n == 1:
            off = 16
            (n,) = unpack_from(">Q", data, 8)
        if n == 0:
            n = len(data)
        check(off <= n <= len(data), kind, n)
        yield kind, data[off:n]
        data = data[n:]


def part(data, kind):
    (found,) = (p for k, p in boxes(data) if k == kind)
    return found


def group(kind, i, members, tail=b""):
    return atom(kind, pack(">III", 0, i, len(members)), b"".join(pack(">I", k) for k in members), tail)


def ispe(w, h):
    return atom(b"ispe", pack(">III", 0, w, h))


def pixi(*bits):
    return atom(b"pixi", bytes(4), bytes([len(bits), *bits]))


def aux(name, subtype=b""):
    return atom(b"auxC", bytes(4), name, subtype)


def clap(w, h, x=0, y=0):
    return atom(b"clap", pack(">IIIIiIiI", w, 1, h, 1, x, 2, y, 2))


def coded(codec):
    kind, config, header, packet = SAMPLES[codec]
    return kind, bytes.fromhex(packet), [ispe(64, 64), pixi(8), atom(config, bytes.fromhex(header))]


class Directory:
    def __init__(self, codec, primary=1):
        self.codec = codec
        self.primary = primary
        self.items = {}
        self.refs = []
        self.groups = []
        self.data = bytearray(b"--base--")
        self.ftyp = atom(b"ftyp", codec.encode(), bytes(4), codec.encode(), b"mif1")

    def add(self, i, kind, packet, props=(), *, visible=None, info=b"\0", essential=(), repeats=1):
        check(i not in self.items, i)
        if visible is None:
            visible = i == self.primary
        infe = atom(b"infe", pack(">IHH4s", 0x2000000 | int(not visible), i, 0, kind), info)
        loc = None if packet is None else (len(self.data), len(packet), repeats)
        if packet is not None:
            self.data.extend(packet + b"!")
        self.items[i] = (
            infe,
            loc,
            [
                (p, j in essential or p[4:8] in (b"av1C", b"hvcC", b"auxC", b"irot", b"imir", b"clap"))
                for j, p in enumerate(props)
            ],
        )
        return i

    def image(self, i, *extra, codec=None, **options):
        kind, data, props = coded(codec or self.codec)
        return self.add(i, kind, data, props + list(extra), **options)

    def link(self, kind, src, *targets):
        self.refs.append(
            atom(kind, pack(">HH", src, len(targets)), b"".join(pack(">H", k) for k in targets))
        )

    def encode(self, idat=True):
        count = len(self.items)
        props = []
        ipma = bytearray(pack(">II", 0, count))
        for i, (_, _, assoc) in self.items.items():
            ipma.extend(pack(">HB", i, len(assoc)))
            for prop, essential in assoc:
                if prop not in props:
                    props.append(prop)
                check(len(props) < 128)
                ipma.append((128 if essential else 0) + 1 + props.index(prop))
        iprp = atom(b"iprp", atom(b"ipco", *props), atom(b"ipma", ipma))
        iinf = atom(b"iinf", pack(">IH", 0, count), *(entry[0] for entry in self.items.values()))

        def meta(base):
            locations = []
            for i, (_, location, _) in self.items.items():
                if location is None:
                    continue
                offset, size, n = location
                # A nonzero base and a nonzero relative offset. Repeated
                # spans deliberately reuse the same underlying storage.
                locations.append(
                    pack(">HHHIH", i, int(idat), 0, base + 3, n) + pack(">II", offset - 3, size) * n
                )
            iloc = atom(b"iloc", pack(">IHH", 1 << 24, 0x4440, len(locations)), *locations)
            return atom(
                b"meta",
                bytes(4),
                atom(b"hdlr", bytes(8), b"pict", bytes(13)),
                atom(b"pitm", pack(">IH", 0, self.primary)),
                iloc,
                iinf,
                atom(b"iref", bytes(4), *self.refs) if self.refs else b"",
                iprp,
                atom(b"grpl", *self.groups) if self.groups else b"",
                atom(b"idat", bytes(self.data)) if idat else b"",
            )

        if idat:
            return self.ftyp + meta(0)
        return self.ftyp + meta(len(self.ftyp) + len(meta(0)) + 8) + atom(b"mdat", bytes(self.data))


def layer(d, i, name, *extra, codec=None, **kwargs):
    from common import WORK
    from pathlib import Path

    codec = codec or d.codec
    kind, config, _, _ = SAMPLES[codec]
    prefix = WORK / f"{name}.{codec}"
    w = {"g128": 128, "g256": 256}.get(name, 64)
    bits = {"g10": 10, "g12": 12, "420h": 10, "444h": 10}.get(name, 8)
    props = [
        ispe(w, w),
        pixi(*([bits] * (1 if name.startswith("g") else 3))),
        atom(config, Path(str(prefix) + ".config").read_bytes()),
        *extra,
    ]
    d.add(i, kind, Path(str(prefix) + ".packet").read_bytes(), props, **kwargs)


def depth(codec):
    return (
        b"urn:mpeg:hevc:2015:auxid:2\0"
        if codec == "heic"
        else b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0"
    )


def properties(data):
    iprp = part(part(data, b"meta")[4:], b"iprp")
    table = list(boxes(part(iprp, b"ipco")))
    associations = part(iprp, b"ipma")
    version, count = unpack_from(">II", associations)
    check(version == 0, version)
    links = {}
    pos = 8
    for _ in range(count):
        i, n = unpack_from(">HB", associations, pos)
        pos += 3
        flags = associations[pos : pos + n]
        check(i not in links and len(flags) == n and all(0 < (v & 127) <= len(table) for v in flags), i)
        links[i] = [(v, *table[(v & 127) - 1]) for v in flags]
        pos += n
    check(pos == len(associations), pos)
    return links


def grid(d, i, cols, rows, w, h, *tiles, extra=(), bits=(8,), **opts):
    check(rows * cols == len(tiles), i)
    d.add(
        i,
        b"grid",
        pack(">HBBHH", 0, rows - 1, cols - 1, w, h),
        [ispe(w, h), pixi(*bits), *extra],
        **opts,
    )
    d.link(b"dimg", i, *tiles)
