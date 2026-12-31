# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent AV1/HEVC bitstream, container and auxiliary colour signalling."""

from struct import pack
from common import WORK, CODECS, LIBS, ALPHA, SAMPLES, OK, Comparison, client, one, check, run, save, fnv
from boxes import Directory, atom, aux, grid, ispe, pixi, part, properties


def nclx(v):
    return atom(b"colr", b"nclx", pack(">HHHB", *v[:3], v[3] << 7))


srgb = (1, 13, 6, 1)
limited = (1, 13, 6, 0)
bt = (9, 1, 9, 1)
dci = (11, 17, 6, 1)
p3 = (12, 13, 6, 1)


def coded_color(codec, vui=srgb, mono=False, side="upstream"):
    f = "vui-" + side + "-" + "-".join(str(x) for x in vui) + ("-g" if mono else "") + "." + codec
    if not (WORK / f).exists():
        client(side, "signal", codec, f, int(mono), int(vui[3]), *vui)

    return f


def signal_layer(d, i, vui, container=None, alpha=False):
    c = d.codec
    f = coded_color(c, vui, alpha)
    kind, config, _, _ = SAMPLES[c]
    data = (WORK / f).read_bytes()
    (cfg,) = (p for _, k, p in properties(data)[1] if k == config)
    props = [ispe(64, 64), pixi(*([10] if alpha else [10] * 3)), atom(config, cfg)]
    if container:
        props.append(nclx(container))
    if alpha:
        props.append(aux(ALPHA))
    d.add(i, kind, part(data, b"mdat"), props)


def conflict(codec, a, b, pa=None, pb=None, parent=None, alpha=None):
    d = Directory(codec, 3)
    signal_layer(d, 1, a, pa)
    signal_layer(d, 2, b, pb)
    grid(d, 3, 2, 1, 128, 64, 1, 2, extra=(nclx(parent),) if parent else (), bits=(10, 10, 10))
    if alpha:
        signal_layer(d, 4, srgb, alpha, True)
        signal_layer(d, 5, srgb, alpha, True)
        grid(d, 6, 2, 1, 128, 64, 4, 5, extra=(aux(ALPHA), nclx(alpha)), bits=(10,))
        d.link(b"auxl", 6, 3)
    return d


cases = {
    "override": (srgb, srgb, None, None, limited),
    "range-only": (limited, limited, None, None, srgb),
    "cinema": (dci, dci, None, None, dci),
    "inherited": (limited, srgb, limited, limited),
    "consistent": (srgb, srgb),
    "parent": (srgb, srgb, None, None, bt),
    "vui": (srgb, bt),
    "range": (srgb, limited),
    "tile": (srgb, srgb, bt, srgb),
    "both": (srgb, bt, p3, p3),
    "vui-parent": (srgb, bt, None, None, p3),
    "alpha": (srgb, srgb, None, None, bt, limited),
    "alpha-tile": (srgb, bt, p3, srgb, p3, bt),
    "dci": (srgb, bt, dci, dci, dci, dci),
}


def label(t):
    return "0/0." + ".".join(map(str, t)) if t else "10/0"


def main():
    test = Comparison()
    rows = []
    for codec in CODECS:
        for name, values in cases.items():
            d = conflict(codec, *values)
            test.load(codec, name, d)
            a, b, x, y, parent, alpha = (*values, *([None] * (6 - len(values))))
            mode = "n/a"
            if codec == "avif":
                result = run("./avif", "base.bin")
                if a == b:
                    check(result == [f"128x64,10,{int(bool(alpha))},0"], name, result)
                else:
                    check(
                        result == ["Invalid image grid: Grid image contains mismatched tiles"],
                        name,
                        result,
                    )
                mode = "accepted" if a == b else "tile CICP"
            expected = parent or x or a
            warnings = int(parent is not None and parent != (x or a))
            infos = []
            for s in LIBS:
                v = one(s, "signal", "read", "base.bin", 99, 99, 1)
                check(v[1:4] == [label(parent or x), OK, label(expected)], name, v)
                infos.append((v, (WORK / "signal.raw").read_bytes()))
            check(infos[0] == infos[1], codec, name)
            for strict in range(4):
                for space, chroma in ((99, 99), (1, 10), (1, 11), (1, 14)):
                    result = test.call("serial", 3, strict, 0, space, chroma)
                    count = warnings + int(bool(strict & 2) and name == "override")
                    check(
                        result[5] == OK and result[7].split() == ["2/152"] * count,
                        codec,
                        name,
                        strict,
                        result,
                    )
            # Only tile completion order may change in the C++ implementation.
            # Never let it affect Rust pixels, metadata or the warning history.
            for space, chroma in ((99, 99), (1, 10)):
                left = one("upstream", "probe", "base.bin", "serial", 3, 0, 0, space, chroma)
                for _ in range(3):
                    check(
                        left == one("rust", "probe", "base.bin", "parallel", 3, 0, 0, space, chroma),
                        codec,
                        name,
                        chroma,
                    )
            rows.append(
                [
                    codec,
                    name,
                    label(a),
                    label(b),
                    label(x),
                    label(y),
                    label(parent),
                    label(alpha),
                    label(expected),
                    warnings,
                    mode,
                    fnv(infos[0][1]),
                ]
            )
    test.report("profile-calls")
    save(
        "profiles",
        "codec case bitstream1 bitstream2 tile1 tile2 canvas alpha decoded warnings libavif native",
        rows,
    )


if __name__ == "__main__":
    main()
