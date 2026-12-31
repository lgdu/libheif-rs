# SPDX-License-Identifier: LGPL-3.0-or-later
"""Directory reads before decoding, after edits and with an unavailable hidden identity."""

import os
from struct import pack
from boxes import Directory, aux, clap, coded, depth, group, grid, ispe, layer, part, pixi, properties
from common import ALPHA, CODECS, LIBS, OK, WORK, Comparison, atom, check, client, fnv, run, save


def prefixes():
    rows = []
    for main in (b"mif1", b"heic", b"avif", b"z235"):
        packet = main + b"v001" + b"a235b235c235heicavifmif1"
        full = pack(">I4sQ", 1, b"ftyp", 16 + len(packet)) + packet
        prefixes = []
        for i in range(len(full) + 1):
            p = WORK / f"b{i}"
            p.write_bytes(full[:i])
            prefixes.append(p)
        a, b = [client(side, "brands", *prefixes) for side in LIBS]
        check(a == b and len(a) == 50, main)
        for i, line in enumerate(a[1:]):
            v = line.split(",")[1:]
            check(i == int(v[0]), v)
            rows.append((main.decode(), *v))
        check(v[-2:] == ["6", "61323335 62323335 63323335 68656963 61766966 6d696631"], v)
    save(
        "brands",
        "ftyp bytes major minor legacy type jpeg mime list supported avif mif1 count brands",
        rows,
    )


def cover(test, codec):
    d = Directory(codec, 81)
    d.image(81)
    d.add(82, b"iden", None, [ispe(64, 64), atom(b"q235", b"-"), pixi(8)])
    d.link(b"dimg", 82, 99)
    data = (WORK / f"short.{codec}").read_bytes() + atom(b"meta", part(d.encode(), b"meta"))
    (WORK / "hidden.bin").write_bytes(data)
    run("./make", "strict")
    test.load(codec, "missing-hidden", data)
    check(test.call("info", 0) == [OK, OK, "81", "81", "81 82"], codec)
    check(test.call("refs", 82) == [OK, "64696d67.99"], codec)
    for strict in (0, 1):
        test.raw(81, strict)
        check(
            test.call("decode", 82, strict, 0, 99, 99)
            == [OK, OK, "64.64.64.64.-1.0.0", "2/2000", "99.99", "2/0"],
            codec,
        )


def extents(test, codec):
    for idat in (False, True):
        for n in (2, 4, 32):
            d = Directory(codec)
            d.image(1)
            packet = b"123456789"
            d.add(2, b"mime", packet, info=b"meta\0text/plain\0\0", repeats=n)
            d.link(b"cdsc", 2, 1)
            size = n * len(packet)
            tail = [OK, "0", str(size), fnv(packet * n)]
            test.load(codec, ("idat" if idat else "mdat") + f"-{n}", d.encode(idat))
            for cap in (0, size - 1, size):
                check(
                    test.call("item", 2, 1, cap)[-4:]
                    == (tail if cap != size - 1 else ["6/1000", "", "", ""]),
                    cap,
                )
            test.call(
                "item",
                2,
                1,
                0,
                size - 1,
                difference=lambda a, b: a[:-4] == b[:-4]
                and a[-4:] == tail
                and b[-4:] == ["6/1000", "", "", ""],
            )
            check(test.call("item", 2, 1, 0, size)[-4:] == tail, size)


def optional(test, codec):
    for x in (1, 2):
        for kind in (b"q235", b"uuid"):
            for essential in (True, False):
                t, packet, props = coded(codec)
                payload = b"a\0b\xff"
                value = (bytes(range(16)) if kind == b"uuid" else b"") + payload
                props.insert(x, atom(kind, value))
                d = Directory(codec)
                d.add(1, t, packet, props, essential=[x] if essential else [])
                file = d.encode()
                case = f"{kind.decode()}-{x}-{'required' if essential else 'optional'}"
                test.load(codec, case, file)
                test.call("info", 0, expected="4/3007" if essential else OK)
                if essential:
                    continue
                props = test.call("props", 1)[1]
                check(props.split()[x] == f"{x + 1}.{kind.hex()}.4.{fnv(payload)}", props)
                test.raw(1, 1)
                added = None
                if os.getenv("P24_WRITEBACK") == "1":
                    test.call(
                        "property", 1, "added.bin",
                        difference=lambda a, b: a == [OK, "4/0", "0", "4/0"] and b == [OK, OK, "5", OK],
                    )
                    added = (WORK / "added.bin").read_bytes()
                else:
                    check(test.call("property", 1, "added.bin")[1:] == ["4/0", "0", "4/0"], case)
                run("./make", "edit")
                after = (WORK / "edited.bin").read_bytes()
                before = properties(file)[1]
                check(
                    (added is None or properties(added) == properties(after))
                    and before[x] == (x + 1, kind, value)
                    and properties(after)[1] == before + [(5, b"pasp", pack(">II", 4, 3))],
                    case,
                )
                test.load(codec, case + "-edit", after)
                check(test.call("props", 1) == [OK, props + " 5.70617370"], case)
                test.raw(1, 1)


def masters(test, codec):
    d = Directory(codec, 2)
    d.add(
        1,
        b"mime",
        b"pre\x00data",
        [atom(b"elng", bytes(4), b"zh-CN\0")],
        info="标题\0text/plain\0\0".encode(),
    )
    d.image(2)
    d.image(3, visible=True, codec=next(k for k in CODECS if k != codec))
    d.link(b"cdsc", 1, 2)
    layer(d, 4, "g8")
    d.link(b"thmb", 4, 2, 3)
    layer(d, 5, "g8", aux(depth(codec), (WORK / "nonlinear.sei").read_bytes()))
    d.link(b"auxl", 5, 2, 3)
    test.load(codec, "mixed", d)
    run("./make", "depth")
    run("./make", "masters")
    switched = (WORK / "edited.bin").read_bytes()
    check(test.call("info", 0) == [OK, OK, "2", "2 3", "1 2 3 4 5"], codec)
    check(
        test.call("choose", 3)
        == [OK, "0/0.3.0.1", "0/0.2.1.0", "0/0.3.0.1", OK, "3", "2 3", "1 2 3 4 5"],
        codec,
    )
    check(
        test.call("item", 1, 0, 0)[3:]
        == ["标题", "text/plain", "", "-", OK, "zh-CN", OK, "-1", "8", fnv(b"pre\x00data")],
        codec,
    )
    for i in range(1, 6):
        test.call("refs", i)
        test.call("item", i, 1, 0)
        if i > 1:
            test.raw(i)
    for i in (2, 3):
        fields = test.call("relations", i, 0)
        # The public 1.23.7 C API omits the curve. The Rust reader above
        # checks all three original nonlinear model coefficients.
        check(
            fields[1] == "4.64.64" and fields[3] == "5.3.1111.0.25.64.-2.30.7.0.cbf29ce484222325", fields
        )

    previous = [test.call("item", i, 0, 0) for i in range(1, 6)]
    test.load(codec, "mixed-edited", switched)
    check(test.call("info", 0) == [OK, OK, "3", "2 3", "1 2 3 4 5"], codec)
    for i, record in enumerate(previous, 1):
        check(test.call("item", i, 0, 0) == record, codec, i)
    test.raw(0)


def auxiliary(test, codec):
    for chain in (True, False):
        d = Directory(codec)
        for i, name in enumerate(("g256", "g128", "g8"), 1):
            layer(d, i, name)
        d.link(b"thmb", 2, 1)
        d.link(b"thmb", 3, 2 if chain else 1)
        if chain:
            test.load(codec, "thmb-chain", d)
            test.call("info", 0, expected="2/2000")
            continue
        subtype = b"\0\xff\0test"
        labels = (ALPHA, depth(codec), b"urn:q235:aux\0")
        for i, (label, suffix) in enumerate(
            zip(labels, (b"", (WORK / "nonlinear.sei").read_bytes(), subtype)), 4
        ):
            layer(d, i, "g8", aux(label, suffix))
            d.link(b"auxl", i, 1)
        test.load(codec, "thmb-aux", d)
        test.call("info", 0)
        for mask in (0, 2, 4, 6):
            fields = test.call("relations", 1, mask)
            check(
                fields[1] == "2.128.128 3.64.64"
                and fields[2]
                == " ".join(
                    f"{i}.{label[:-1].decode()}"
                    for i, (label, flag) in enumerate(zip(labels, (2, 4, 0)), 4)
                    if not mask & flag
                ),
                fields,
            )
        for i in range(2, 7):
            test.raw(i)
        check(properties(d.encode())[6][-1][2] == bytes(4) + labels[-1] + subtype, codec)
        run("./make", "edit")
        check(properties((WORK / "edited.bin").read_bytes())[6] == properties(d.encode())[6], codec)
    d = Directory(codec)
    ops = [clap(48, 54), atom(b"irot", b"\x01")]
    layer(d, 1, "420h", *ops)
    layer(d, 2, "g12", aux(ALPHA), *ops)
    d.link(b"auxl", 2, 1)
    test.load(codec, "10-12-clap-rotate", d)
    for ignore in (0, 1):
        master = test.raw(1, 1, ignore)
        alpha = test.raw(2, 1, ignore)
        check(master[2] == "64.64.54.48.10.1.0" and master[4] == "0.1", master)
        check(master[-1].split()[-1][2:] == alpha[-1].strip()[2:] and ".16.12." in alpha[-1], alpha)


def pyramid(test, codec):
    d = Directory(codec)
    for i in (1, 4):
        layer(d, i, "g8", visible=True)
        layer(d, i + 1, "g128", visible=True)
        tiles = list(range(10 + 2 * i, 14 + 2 * i))
        grid(d, i + 2, 2, 2, 256, 256, *tiles, visible=True)
        for tile in tiles:
            layer(d, tile, "g128")
    extra = pack(">HH", 128, 128) + b"".join(pack(">HHH", n, x, x) for n, x in ((4, 0), (2, 0), (1, 1)))
    d.groups = [
        group(b"pymd", 8, [1, 2, 3], extra),
        group(b"pymd", 9, [4, 5, 6], extra),
        group(b"altr", 10, [3, 6]),
    ]
    test.load(codec, "pyramid", d)
    groups = ["70796d64.8.1 2 3", "70796d64.9.4 5 6", "616c7472.10.3 6"]
    for i in range(7):
        for kind in ("all", "pymd", "altr"):
            values = [
                s
                for s in groups
                if (kind == "all" or s.startswith(kind.encode().hex()))
                and (not i or str(i) in s.split(".")[2].split())
            ]
            check(test.call("groups", i, kind) == [OK, "|".join(values)], codec, i, kind)
        if i:
            test.raw(i)

    run("./make", "pyramid")
    test.load(codec, "remap-pyramid", (WORK / "edited.bin").read_bytes())
    check(
        test.call("groups", 0, "all") == [OK, "70796d64.8.6 2 126|70796d64.9.4 5 1|616c7472.10.126 1"],
        codec,
    )
    test.raw(126)


def main():
    prefixes()
    test = Comparison()
    for codec in CODECS:
        for op in (cover, extents, optional, masters, auxiliary, pyramid):
            op(test, codec)
    test.report("directory")


if __name__ == "__main__":
    main()
