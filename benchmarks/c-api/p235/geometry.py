# SPDX-License-Identifier: LGPL-3.0-or-later
"""Cross-check nested windows, tile reads, serial and parallel alpha and ordering of transforms."""

import numpy as np
from struct import pack
from boxes import Directory, atom, aux, clap, grid, ispe, layer, pixi, properties
from common import CODECS, LIBS, WORK, ALPHA, Comparison, OK, check, fnv, one, run, save
from compact import reference

R = atom(b"irot", b"\1")
M = atom(b"imir", b"\1")


def chain(codec, shift=0):
    d = Directory(codec, 8)
    b = 10 if codec == "heic" else 8
    layer(d, 1, "420h" if b == 10 else "422")
    w = h = 64
    for k in range(1, 8):
        ops = []
        ow, oh = w, h
        if k <= 6:
            x = 1 + ((k + shift) % 2)
            y = 1 + shift
            w -= 4
            h -= 6
            ops.append(clap(w, h, x * 2 - 4, y * 2 - 6))
        if codec == "avif" and k in (2, 5):
            ops.append(R)
            w, h = h, w
        d.add(k + 1, b"iden", None, [ispe(ow, oh), pixi(b, b, b)] + ops)
        d.link(b"dimg", k + 1, k)
    return d


def joined(codec):
    d = Directory(codec, 6)
    layer(d, 1, "420")
    layer(d, 2, "420b")
    grid(d, 3, 2, 1, 128, 64, 1, 2, bits=(8, 8, 8))
    crop = clap(114, 58, -8, -2)
    for i, ops in [(4, [M, crop]), (5, [crop, M])]:
        d.add(i, b"iden", None, [ispe(128, 64), pixi(8, 8, 8)] + ops)
        d.link(b"dimg", i, 3)
    grid(d, 6, 1, 2, 114, 116, 4, 5, bits=(8, 8, 8))
    return d


def trans(codec, clip):
    d = Directory(codec, 3)
    for i in [1, 2]:
        layer(d, i, ["420", "420b"][i - 1], clap(60, 58, -2, 0), R)
    grid(d, 3, 2, 1, 116, 60, 1, 2, bits=(8, 8, 8), extra=(clap(111, 55, -1, 1),) if clip else ())
    return d


def prem(codec, flags, overlay=False):
    d = Directory(codec, 3)
    for i in [1, 2]:
        layer(d, i, ["420", "420b"][i - 1])
        if flags[i - 1] == "-":
            continue
        layer(d, i + 3, "g8", aux(ALPHA))
        d.link(b"auxl", i + 3, i)
        if flags[i - 1] == "p":
            d.link(b"prem", i, i + 3)
    if overlay:
        d.add(
            3,
            b"iovl",
            pack(">HHHHHHHhhhh", 0, 2, 4, 6, 256, 99, 64, 0, 0, 35, 0),
            [ispe(99, 64), pixi(8, 8, 8)],
        )
        d.link(b"dimg", 3, 1, 2)
    else:
        grid(d, 3, 2, 1, 128, 64, 1, 2, bits=(8, 8, 8))
    return d


def crops():
    test = Comparison()
    for codec in CODECS:
        for shift in (0, 1):
            d = chain(codec, shift)
            test.load(codec, f"phase-{shift}", d)
            run("./paths", codec, "chain")
            for i in d.items:
                for strict in (0, 1):
                    v = test.call("decode", i, strict, 0, 99, 99, "native")
                    check(v[5] == OK and v[7] == "", codec, shift, i, v)
                    check(
                        (WORK / "native").read_bytes() == (WORK / f"decoded-{i}.yuv").read_bytes(),
                        codec,
                        shift,
                        i,
                    )
                    skip = test.call("decode", i, strict, 1, 99, 99)
                    # Skipping *all* transforms breaks ispe registration on
                    # identities whose inputs were already cropped.
                    check(skip[5] == (OK if i <= 2 else "2/129"), codec, shift, i, skip)
    test.report("windows")


def grids():
    test = Comparison()
    edges = []
    for codec in CODECS:
        for mode in ("join", "tiles", "clip"):
            join = mode == "join"
            d = joined(codec) if join else trans(codec, mode == "clip")
            test.load(codec, mode, d)
            sizes = run("./paths", codec, mode)
            check(len(sizes) == 2, sizes)
            for i in d.items:
                v = test.call("decode", i, 0, 0, 99, 99, "native")
                check(v[5] == OK and v[7] == "", codec, mode, i, v)
                check(
                    (WORK / "native").read_bytes() == (WORK / f"decoded-{i}.yuv").read_bytes(),
                    codec,
                    mode,
                    i,
                )
            if join:
                # For a 128x64 shared input mirrored on the horizontal
                # axis, left=3 and right=11 give distinct opposite edges.
                luma = np.fromfile(WORK / "decoded-3.yuv", dtype="u1", count=8192).reshape(64, 128)
                for i, expected in [(4, luma[2:60, ::-1][:, 3:117]), (5, luma[2:60, 3:117][:, ::-1])]:
                    actual = np.fromfile(WORK / f"decoded-{i}.yuv", dtype="u1", count=114 * 58).reshape(
                        58, 114
                    )
                    check(np.array_equal(actual, expected), codec, i)
            portions = []
            for k, size in enumerate(sizes):
                x, y = (0, k) if join else (k, 0)
                for op in ("tile444", "tile"):
                    result = test.call(op, d.primary, x, y, 0, "block")
                    check(result[3] == OK, codec, mode, result)
                    if op == "tile444":
                        check(
                            (WORK / "block").read_bytes() == (WORK / f"full-{k}.yuv").read_bytes(),
                            codec,
                            mode,
                            k,
                        )
                w, h = map(int, size.split(","))
                part = np.fromfile(WORK / f"visible-{k}.yuv", dtype="u1").reshape(3, h, w)
                portions.append(part)
                edges.append(
                    [
                        codec,
                        mode,
                        x,
                        y,
                        w,
                        h,
                        fnv(part[:, :, 0].tobytes()),
                        fnv(part[:, :, -1].tobytes()),
                        fnv(part.tobytes()),
                    ]
                )
            combined = np.concatenate(portions, axis=1 if join else 2)
            check(combined.tobytes() == (WORK / f"decoded-{d.primary}.yuv").read_bytes(), codec, mode)
            if mode == "tiles":
                full = combined
            if mode == "clip":
                check(np.array_equal(combined, full[:, 3:58, 2:113]), codec, mode)
    test.report("transforms")
    save("edges", "codec case x y width height first last native", edges)


def orientations():
    orders = ["", "m1", "r2", "m0", "r3m1", "r3", "r3m0", "r1"]
    test = Comparison()
    for codec in CODECS:
        for side in LIBS:
            for n, order in enumerate(orders, 1):
                path = "regular.bin"
                check(one(side, "compact", codec, 129, n, path) == [OK], codec, side, n)
                data = (WORK / path).read_bytes()
                table = properties(data)
                check(sorted(table) == [1, 2], table.keys())
                for j in (1, 2):
                    actual = "".join(
                        k.decode()[1] + str(p[0]) for _, k, p in table[j] if k in (b"irot", b"imir")
                    )
                    check(actual == order, codec, side, n, actual)
                test.load(codec, f"{side}-{n}-{order}", data)
                for i in (1, 2):
                    test.call("props", i)
                    for ignore in (0, 1):
                        pixels = test.raw(i, ignore=ignore)[-1]
                        for k in range(4) if i == 1 else [3]:
                            check(
                                reference(k, 1 if ignore else n) in pixels, codec, side, n, i, k, pixels
                            )
    test.report("orientation")


def association():
    test = Comparison()
    rows = []
    for codec in CODECS:
        for overlay in [False, True]:
            for flags in ["pp", "ss", "ps", "sp", "p-", "-p", "s-", "-s"]:
                mode = "overlay" if overlay else "grid"
                test.load(codec, mode + "-" + flags, prem(codec, flags, overlay))
                for i in (1, 2):
                    child = test.raw(i)
                    check(child[6][-1] == str(int(flags[i - 1] == "p")), flags, child)
                mixed = not overlay and flags in ("ps", "sp")
                if mixed:
                    run("./paths", codec, "mixed")
                for strict in (0, 1):
                    for cs, ch in ((99, 99), (1, 11)):
                        args = (3, strict, 0, cs, ch)
                        baseline = test.call("serial", *args)
                        if not overlay and "-" in flags:
                            check(baseline[5:] == ["2/118"], codec, flags, baseline)
                        else:
                            check(
                                baseline[5] == OK
                                and baseline[6][-1] == str(int(not overlay and flags[0] == "p")),
                                codec,
                                flags,
                                baseline,
                            )
                        # Upstream parallel decoding can choose either
                        # child's flag. Never allow pixels or warnings to vary.
                        states = set()
                        for k in range(4 if mixed else 1):
                            a, b = [one(s, "probe", "base.bin", "parallel", *args) for s in LIBS]
                            check(b == baseline, codec, flags, b)
                            if mixed:
                                check(
                                    a[:6] == b[:6]
                                    and a[6][:-1] == b[6][:-1]
                                    and a[6][-1] in "01"
                                    and a[7:] == b[7:],
                                    codec,
                                    flags,
                                    a,
                                    b,
                                )
                                states.add(a[6][-1])
                            else:
                                check(a == baseline, codec, flags, a)
                        rows.append(
                            [
                                codec,
                                mode,
                                flags,
                                strict,
                                ch,
                                baseline[5],
                                baseline[6][-1] if len(baseline) > 6 else "-",
                                ",".join(sorted(states)) or "serial",
                                baseline[-1],
                            ]
                        )
    test.report("association")
    save(
        "parallel-alpha",
        "codec case tiles strict chroma status serial_and_rust upstream_flags planes",
        rows,
    )


if __name__ == "__main__":
    crops()
    grids()
    orientations()
    association()
