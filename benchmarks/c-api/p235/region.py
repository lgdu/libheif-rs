# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check callbacks against independent iloc and icef decoding, then compare public C readers."""

import os
from pathlib import Path
from struct import unpack_from
from common import LIBS, WORK, check, one, run, OK, save
from boxes import part, properties


def units(item, method, data, depth, rect):
    x, y, w, h = rect
    cols, rows = (3, 2) if item == 1 else (2, 3)
    size = 24 * 18 * (24 if item == 1 else depth) // 8
    samples = 24 * 18 * (3 if item == 1 else (depth + 7) // 8)
    loc = part(part(data, b"meta")[4:], b"iloc")
    check(loc[:8] == bytes.fromhex("0000000044400002"))
    n = unpack_from(">I", loc, 8 + 18 * (item - 1) + 14)[0]
    tags = {kind: v for _, kind, v in properties(data)[item]}
    if method == "whole":
        check(b"icef" not in tags)
        return [(item, 0, n)], size + samples
    if method == "raw":
        check(b"cmpC" not in tags and size == n)
        sizes = [n // 6] * 6
    else:
        table = tags[b"icef"]
        check(table[:5] == bytes.fromhex("000000000c"))
        count = unpack_from(">I", table, 5)[0]
        check(count == (18 * cols if method == "rows" else 6))
        sizes = unpack_from(f">{count}I", table, 9)
        check(sum(sizes) == n)
    tw, th = 24 // cols, 18 // rows
    selected = []
    offset = 0
    for k, length in enumerate(sizes):
        j, i = divmod(k // (len(sizes) // 6), cols)
        if i * tw < x + w and (i + 1) * tw > x and j * th < y + h and (j + 1) * th > y:
            selected.append((item, offset, offset + length))
        offset += length
    return selected, (size + samples) // 6


def cases(lines):
    for line in lines:
        m, a, *values, trace = line.split(",")
        depth, x, y, w, h, budget, failed = map(int, values)
        data = (WORK / f"pair-{m}-{a}.heif").read_bytes()
        r, cb = units(1, m, data, depth, (x, y, w, h))
        s, ab = units(2, a, data, depth, (x, y, w, h))
        actual = [tuple(map(int, chunk.split(":"))) for chunk in trace.split()]
        check(actual == r + s, m, a, x, y, actual, r + s)
        check(budget == max(cb, ab) + w * h * (3 + (depth + 7) // 8))
        yield [
            m,
            a,
            depth,
            x,
            y,
            w,
            h,
            len(r),
            len(s),
            sum(end - start for _, start, end in actual),
            len(part(data, b"mdat")),
            budget,
            failed,
        ]


def interoperability(rows):
    for m, a, d, *_ in rows[::5]:
        f = f"pair-{m}-{a}.heif"
        for request in (
            ("tile", 1, 0, 0),
            ("tile444", 1, 0, 0),
            ("tile", 1, 1, 0),
            *(
                ("serial", 1, 0, 0, sp, ch)
                for sp, ch in [(99, 99), (1, 11), (1, 14), (1, 15), (0, 1), (0, 2), (0, 3)]
            ),
        ):
            src, dst = [one(side, "probe", f, *request) for side in LIBS]
            tile = request[0].startswith("tile")
            e = src[3 if tile else 5]
            check(
                src == dst
                and e
                == (("5/0" if m == a == "whole" else "5/2006") if tile and request[2] != 0 else OK),
                f,
                request,
                src,
                dst,
            )
            yield [m, a, d, " ".join(map(str, request)), e, src[-1].strip() if e == OK else ""]


if __name__ == "__main__":
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    rows = list(cases(run("./region")))
    check(len(rows) == 180)
    save(
        "ranges",
        "main alpha depth x y w h color_reads mask_reads input_bytes total_bytes budget failed_reads",
        rows,
    )
    save("alpha-storage", "main alpha depth request result planes", interoperability(rows))
