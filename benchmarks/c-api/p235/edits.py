# SPDX-License-Identifier: LGPL-3.0-or-later
"""Edit relationships and display data without recompressing packets."""

import os
from struct import pack, unpack_from
from boxes import Directory, boxes, group, ispe, layer, part, pixi, properties
from common import CODECS, OK, WORK, Comparison, atom, check, run


def display(codec):
    def mdcv(max_lum):
        return atom(
            b"mdcv", pack(">8HII", 35400, 14600, 8500, 39850, 6550, 2300, 15635, 16450, max_lum, 50)
        )

    def amve(k):
        return atom(b"amve", pack(">IHH", k * 15000, 15635 + k, 16450 + k))

    def ndwt(k):
        return atom(b"ndwt", pack(">II", 0, k * 10000))

    d = Directory(codec)
    for i in (1, 2):
        layer(
            d,
            i,
            "420",
            mdcv(10_000_000),
            amve(1),
            ndwt(1),
            amve(2),
            ndwt(2),
            atom(b"clli", pack(">HH", 1000, 400)),
            visible=True,
        )
    return d


def shared(codec):
    d = Directory(codec)
    layer(d, 1, "g128")
    layer(d, 2, "420")
    d.add(
        3,
        b"iovl",
        pack(">7Hhh", 0, 0, 0, 0, 65535, 64, 64, 0, 0),
        [ispe(64, 64), pixi(8, 8, 8)],
        visible=True,
    )
    d.link(b"thmb", 2, 1)
    d.link(b"dimg", 3, 2)
    d.link(b"q235", 2, 1, 3)
    d.groups = [group(b"altr", 9, [1, 3])]
    return d


def movie(codec):
    d = Directory(codec)
    layer(d, 1, "420", atom(b"clli", pack(">HH", 1000, 400)))
    data = (WORK / f"short.{codec}").read_bytes()
    check([k for k, _ in boxes(data)] == [b"ftyp", b"mdat", b"moov"], codec)
    track_light = atom(b"clli", pack(">HH", 2000, 900))
    edit = atom(b"edts", atom(b"elst", pack(">IIIII", 0, 1, 118, 0, 1 << 16)))

    def add(k, p):
        if k in (b"moov", b"trak", b"mdia", b"minf", b"stbl"):
            return atom(k, *(add(t, c) for t, c in boxes(p)))
        if k == b"stsd":
            ((kind, entry),) = boxes(p[8:])
            return atom(k, p[:8], atom(kind, entry, track_light))
        return atom(k, p) + (edit if k == b"tkhd" else b"")

    return b"".join(add(k, p) for k, p in boxes(data)) + atom(b"meta", part(d.encode(), b"meta"))


def change(op):
    run("./make", op)
    return (WORK / "edited.bin").read_bytes()


def relationships(test, codec):
    test.load(codec, "overlay", shared(codec))
    pixels = [test.raw(i) for i in range(1, 4)]
    check(test.call("refs", 2) == [OK, "74686d62.1|71323335.1 3"], codec)
    test.load(codec, "remap", change("shared"))
    check(test.call("info", 0) == [OK, OK, "1", "1 3", "1 3 112"], codec)
    check(test.call("refs", 112) == [OK, "74686d62.3|71323335.3 1"], codec)
    check(test.call("refs", 1) == [OK, "64696d67.112"], codec)
    check(test.call("relations", 3, 0) == [OK, "112.64.64", "", ""], codec)
    check(test.call("groups", 0, "all") == [OK, "616c7472.9.3 1"], codec)
    for i, old in zip((3, 112, 1), pixels):
        check(test.raw(i) == old, codec, i)


def lights(test, codec):
    d = display(codec)
    data = d.encode()
    test.load(codec, "shared-display", data)
    original = properties(data)
    check(original[1] == original[2], codec)
    first = [OK, "1.1000.400", "1.10000000.50", "1.15000.15636.16451", "10000"]
    for i in (1, 2):
        check(test.call("light", i) == first, codec)
        test.call("props", i)
    copy = change("display")
    after = properties(copy)
    check(
        after[2] == original[2] and after[1][:3] == original[1][:3] and after[1][4:] == original[1][6:],
        codec,
    )
    id_, kind, payload = after[1][3]
    check(
        id_ != original[1][3][0]
        and kind == b"mdcv"
        and payload == original[1][3][2][:16] + pack(">II", 7_000_000, 50),
        codec,
    )
    test.load(codec, "private-display", copy)
    check(test.call("light", 2) == first, codec)
    check(
        test.call("light", 1) == [OK, "1.1000.400", "1.7000000.50", "1.30000.15637.16452", "20000"],
        codec,
    )
    for i in (1, 2):
        test.call("props", i)
        test.raw(i)


def samples(data):
    track = part(part(data, b"moov"), b"trak")
    check(unpack_from(">II", part(part(track, b"edts"), b"elst"), 4) == (1, 118))
    stbl = part(part(part(track, b"mdia"), b"minf"), b"stbl")
    sizes = part(stbl, b"stsz")
    check(unpack_from(">II", sizes, 4) == (0, 2))
    check(unpack_from(">IIII", part(stbl, b"stsc"), 4) == (1, 1, 1, 1))
    lengths = unpack_from(">II", sizes, 12)
    offsets = unpack_from(">II", part(stbl, b"stco"), 8)
    packets = [data[i : i + n] for i, n in zip(offsets, lengths)]
    check(tuple(map(len, packets)) == lengths and packets[0] != packets[1])
    check(b"".join(packets) == [v for k, v in boxes(data) if k == b"mdat"][-1])
    return packets


def check_cover(data, codec):
    iloc = part(part(data, b"meta")[4:], b"iloc")
    check(unpack_from(">IHHHHH", iloc) == (0, 0x4400, 1, 1, 0, 1))
    i, n = unpack_from(">II", iloc, 14)
    check(data[i : i + n] == (WORK / f"420.{codec}.packet").read_bytes())
    check([k for k, _ in boxes(data)].count(b"mdat") == 2)


def brands(test, codec):
    data = movie(codec)
    old = samples(data)
    ft = part(data, b"ftyp")
    # First relocate the idat cover and movie into separate mdat boxes.
    # Next exercise an actual ftyp size change on those two data boxes.
    test.load(codec, "split", data)
    split = change("repack")
    check_cover(split, codec)
    check(samples(split) == old and part(split, b"ftyp") == ft)
    image = test.raw(1)
    for step in ("two-mdats", "add-brands", "add-again"):
        test.load(codec, step, split)
        check(test.raw(1) == image, step)
        check(test.call("light", 1)[1] == "1.1000.400", step)
        check(test.call("timeline", 1) == [OK, "0/0.2000.900", "0/0.2000.900", "13/0"], step)
        if os.getenv("P24_WRITEBACK") == "1":
            test.call(
                "brand", 0, "branded.bin",
                difference=lambda a, b: a == [OK, "4/0"] and b == [OK, OK],
            )
            branded = (WORK / "branded.bin").read_bytes()
            check_cover(branded, codec)
            check(samples(branded) == old and part(branded, b"ftyp") == ft + b"q235s235", step)
        else:
            check(test.call("brand", 0, "branded.bin") == [OK, "4/0"], step)
        copy = change("movie")
        check_cover(copy, codec)
        check(samples(copy) == old and part(copy, b"ftyp") == ft + b"q235s235", step)
        if step != "two-mdats":
            check(copy == split, step)
        split = copy


def main():
    test = Comparison()
    for codec in CODECS:
        relationships(test, codec)
        lights(test, codec)
        brands(test, codec)
    test.report("edits")


if __name__ == "__main__":
    main()
