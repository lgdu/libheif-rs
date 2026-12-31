# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent and mixed pyramids, including a video track in each ID allocation order."""

import os
from pathlib import Path
from struct import unpack_from
from boxes import part
from common import CODECS, LIBS, OK, WORK, check, one, save


def inspect(data, unified, items, high, track, group):
    ft = part(data, b"ftyp")[8:]
    check((b"unif" in [ft[i : i + 4] for i in range(0, len(ft), 4)]) == bool(unified))
    meta = part(data, b"meta")[4:]
    check(unpack_from(">H", part(meta, b"pitm"), 4) == (high,))
    check(unpack_from(">II", part(part(meta, b"grpl"), b"pymd"), 4) == (group, 2))
    if track:
        h = part(part(part(data, b"moov"), b"trak"), b"tkhd")
        check(unpack_from(">I", h, 20 if h[0] else 12) == (track,))
    if unified:
        ids = items + [group] + ([track] if track else [])
        check(len(set(ids)) == len(ids) and min(ids) > 0, ids)


def case(codec, grid, order, unified, writer):
    p = "out.bin"
    numbers = one(writer, "layers", "write", codec, grid, order, unified, p)
    key = (codec, grid, order, unified, writer)
    check(numbers[4:] == [OK, OK], key, numbers)
    low, high, track, group = map(int, numbers[:4])
    check(low == 1 + (order == 0 and unified) and high == low + 1 + grid * 4, key, numbers)
    check(track == (0 if order == 3 else 1 if order == 0 or not unified else high + order), key, numbers)
    check(group == (high + 1 + (order == 1) if unified else 1), key, numbers)
    side = grid + 1
    for reader in LIBS:
        check(
            one(reader, "layers", "read", group, p)
            == [str(high), f"{low}.2.1.1", f"{high}.1.{side}.{side}"],
            key,
        )
    items = list(range(low, high + 1))
    inspect((WORK / p).read_bytes(), unified, items, high, track, group)

    def probe(*args):
        a, b = [one(reader, "probe", p, *args) for reader in LIBS]
        check(a == b and a[0] == OK, key, args, a, b)
        return a[1:]

    check(probe("info", 0) == [OK, str(high), f"{low} {high}", " ".join(map(str, items))], key)
    check(probe("refs", low) == [f"62617365.{high}"], key)
    if track:
        check(probe("timeline", track) == ["0/0.0.0", "0/0.0.0", "13/0"], key)
    hashes = []
    for i in (low, high):
        v = probe("decode", i, 1, 0, 99, 99)
        check(v[0] == v[2] == v[4] == OK and len(v[-1].split()) == 3, key, v)
        hashes.append(v[-1])
    return (*key, low, high, track, group, *hashes)


def main():
    LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    rows = []
    for codec in CODECS:
        for grid in (0, 1):
            for order in range(4):
                for unified in (0, 1):
                    # P16.2 excluded upstream Grid creation. Both readers
                    # still enumerate and decode both pyramid levels.
                    rows.append(case(codec, grid, order, unified, "rust"))
                    if not grid:
                        rows.append(case(codec, grid, order, unified, "upstream"))
                        check(rows[-2][5:9] == rows[-1][5:9], rows[-1][:5])
    save("layers", "codec grid order unified writer low high track group low_planes high_planes", rows)


if __name__ == "__main__":
    main()
