# SPDX-License-Identifier: LGPL-3.0-or-later
"""Codec budgets, mixed native planes and explicitly requested 12-bit RGBA."""

import numpy as np
from common import ALPHA, CODECS, LIBS, OK, WORK, check, one, run, save, fnv
from boxes import Directory, aux, layer, depth


def related(codec):
    d = Directory(codec)
    layer(d, 1, "g128")
    layer(d, 2, "g8")
    layer(d, 3, "g10", aux(depth(codec)))
    d.link(b"auxl", 3, 1)
    d.link(b"thmb", 2, 1)
    return d.encode()


def threads():
    rows = []
    for codec in CODECS:
        (WORK / "threads.bin").write_bytes(related(codec))
        for i in (1, 2, 3):
            for context, requested in ((0, 0), (1, 0), (4, 0), (4, 1), (1, 4), (0, 2), (4, 17)):
                observed = [
                    list(map(int, one(side, "threads", "threads.bin", i, context, requested)))
                    for side in LIBS
                ]
                target = requested or int(codec == "heic")
                w = 128 if i == 1 else 64
                upstream = [1, target, w]
                rs = [0, -1, w] if codec == "heic" and requested <= 1 else [1, requested or 1, w]
                check(observed == [upstream, rs], codec, i, context, requested, observed, upstream, rs)
                rows.append((codec, i, context, requested, *upstream[:2], *rs[:2], w))
    save(
        "threads",
        "codec item context requested original_calls original_workers rust_calls rust_workers width",
        rows,
    )


def mixed(codec, depth):
    d = Directory(codec)
    layer(d, 1, "420")
    layer(d, 2, f"g{depth}", aux(ALPHA))
    d.link(b"auxl", 2, 1)
    return d.encode()


def alpha():
    planes = []
    wide = []
    for codec in CODECS:
        for bits in (10, 12):
            (WORK / f"mixed-{bits}.{codec}").write_bytes(mixed(codec, bits))
    run(WORK / "precision")
    for codec in CODECS:
        for bits in (10, 12):
            src = np.fromfile(WORK / f"g{bits}.yuv", dtype="<u2").astype(int)
            high = src >> (bits - 8)
            normalized = (src * 4095 + ((1 << bits) - 1) // 2) // ((1 << bits) - 1)
            by_order = {}
            for s, c in ((99, 99), (0, 3), (1, 3), (1, 13), (1, 15)):
                a, b = [
                    one(side, "probe", f"mixed-{bits}.{codec}", "decode", 1, 0, 0, s, c, "out-" + side)
                    for side in LIBS
                ]
                raw = (WORK / "out-upstream").read_bytes()
                check(
                    a == b and b[5] == OK and not b[7] and (WORK / "out-rust").read_bytes() == raw,
                    codec,
                    bits,
                    s,
                    c,
                    a,
                    b,
                )
                for value in b[8].split():
                    k, w, h, stored, valid, digest = value.split(".")
                    expected = bits if c == 99 and k == "6" else 10 if k == "10" else 8
                    check(
                        int(valid) == expected
                        and int(w) == int(h) == (32 if c == 99 and k in ("1", "2") else 64),
                        value,
                    )
                    planes.append((codec, bits, s, c, k, w, h, stored, valid, digest))
                if c == 99:
                    check(
                        raw == (WORK / "420.yuv").read_bytes() + (WORK / f"g{bits}.yuv").read_bytes(),
                        codec,
                        bits,
                    )
                    continue
                if c == 3:
                    check(np.array_equal(np.frombuffer(raw[-4096:], dtype="u1"), high), codec, bits, s)
                    continue
                mode = "<u2" if c == 15 else ">u2"

                def words(data):
                    return np.frombuffer(data, dtype=mode).astype(int).reshape(-1, 4)

                original = words(raw)
                check(np.array_equal(original[:, 3], (high << 2) | (high >> 6)), codec, bits, c)
                adjusted = (original * 4095 + 511) // 1023
                for policy in ("Preserve", "Libheif"):
                    base = f"{codec}-{bits}-{c}-{policy}"
                    natural = bits if policy == "Preserve" else 10
                    normal = (WORK / f"{base}-{natural}.native").read_bytes()
                    if policy == "Libheif":
                        check(normal == raw, base)
                    else:
                        check(np.array_equal(words(normal)[:, 3], src), base)
                    out = (WORK / f"{base}.wide").read_bytes()
                    result = words(out)
                    expected = adjusted.copy()
                    if policy == "Preserve":
                        expected[:, 3] = normalized
                    check(np.array_equal(result, expected), base, np.abs(result - expected).max(axis=0))
                    if c == 15:
                        check(np.array_equal(result, by_order[policy]), base)
                    by_order[policy] = result
                    delta = np.abs(result[:, 3] - normalized)
                    wide.append(
                        (
                            codec,
                            bits,
                            c,
                            policy,
                            natural,
                            len(src),
                            np.count_nonzero(delta),
                            delta.max(),
                            fnv(out),
                        )
                    )
    save("planes", "codec alpha space chroma channel width height bits valid fnv", planes)
    save("rgba12", "codec alpha chroma precision auto_bits pixels changed max_abs fnv", wide)


if __name__ == "__main__":
    threads()
    alpha()
