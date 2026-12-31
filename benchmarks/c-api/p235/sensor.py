# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute CFA sites, defects and correction-table offsets in original sensor coordinates."""

import os
from pathlib import Path
import numpy as np
from common import LIBS, WORK, OK, check, one, save, atom
from boxes import Directory, clap, part, properties


def crop(data, turn):
    d = Directory("unci")
    d.ftyp = atom(b"ftyp", part(data, b"ftyp"))
    props = properties(data)[1]
    items = [atom(k, v) for _, k, v in props] + [clap(15, 11, 1, 1)]
    if turn:
        items.append(atom(b"irot", bytes([turn])))
    d.add(
        1,
        b"unci",
        part(data, b"mdat"),
        items,
        essential=[i for i, (j, _, _) in enumerate(props) if j & 128],
    )
    return d.encode()


raw = np.arange(16 * 12).reshape(12, 16)
bad_y, bad_x = [0, 1, 5, 11], [0, 2, 9, 15]
bad_pairs = [(0, 1), (1, 0), (1, 1), (3, 4), (7, 11), (11, 15)]


def defects(order, turn):
    def axis(seq, values):
        return [list(seq).index(v) for v in values if v in seq]

    y, x = np.divmod(order, 16)
    if turn % 2:
        rows, cols = axis(x[:, 0], bad_x), axis(y[0, :], bad_y)
    else:
        rows, cols = axis(y[:, 0], bad_y), axis(x[0, :], bad_x)
    pairs = []
    for a, b in bad_pairs:
        pairs.extend(np.argwhere(order == a * 16 + b))
    return [" ".join(str(v) for v in line) for line in [rows, cols, [f"{a}:{b}" for a, b in pairs]]]


def expected(order, turn):
    h, w = order.shape
    phase = [("4:1", "5:1.25", "5:1.5", "6:1.75")[2 * (k // 16 % 2) + k % 2] for k in order[:2, :2].flat]
    return [
        OK,
        str(w),
        str(h),
        " ".join(str(v * 17 + 13) for v in order.flat),
        " ".join(phase),
        *defects(order, turn),
        str(w),
        str(h),
        " ".join(f"{v}.25:-{v}.5" for v in order.flat),
    ]


def verify(name, mode, x, y, order, turn):
    def read(side, src=name, opts=(mode, x, y), rewrite=False):
        data = one(side, "sensor", src, *opts, *(["roundtrip.unci"] if rewrite else []))
        return [s.strip() for s in data]

    want = expected(order, turn)
    a = read("upstream")
    rewrite = x < 0 and mode != 1
    b = read("rust", rewrite=rewrite)
    check(
        b == want,
        name,
        mode,
        turn,
        x,
        y,
        [k for k, (first, second) in enumerate(zip(b, want)) if first != second],
        b[:3],
        want[:3],
    )
    check(
        a[:4] == want[:4],
        name,
        mode,
        turn,
        x,
        y,
        "stored pixels",
        a[:3],
        a[3][:32] if len(a) > 3 else "",
    )
    original = expected(raw, 0)
    check(a[5:] == original[5:], name, mode, turn, x, y, "upstream sensor tables")
    check([v.split(":")[1] for v in a[4].split()] == ["1", "1.25", "1.5", "1.75"])
    if rewrite:
        for side in LIBS:
            check(read(side, "roundtrip.unci", (0, -1, -1)) == want, side, name, turn, "rewrite")
    return [
        order.size,
        want[4],
        int(a[4] == want[4]),
        int(a[5:8] == want[5:8]),
        int(a[8:] == want[8:]),
        2 if rewrite else 0,
    ]


def cases():
    for n in (2, 4):
        for method in ("raw", "deflate", "zlib", "brotli"):
            src = f"sensor-{n}-{method}.heif"
            label = [n, method]
            yield [*label, "ignore", 0, -1, -1, *verify(src, 1, -1, -1, raw, 0)]
            yield [*label, "api", 0, -1, -1, *verify(src, 2, -1, -1, raw[1:, 1:], 0)]
            for turn in range(4):
                name = "display.unci"
                (WORK / name).write_bytes(crop((WORK / src).read_bytes(), turn))
                order = np.rot90(raw[1:, 1:], turn)
                yield [*label, "clap", turn, -1, -1, *verify(name, 0, -1, -1, order, turn)]
                # Storage-tile requests keep the original complete tile; clap
                # offsets the public tile lattice but does not crop each tile.
                full = np.rot90(raw, turn)
                for y, band in enumerate(np.vsplit(full, n)):
                    for x, tile in enumerate(np.hsplit(band, n)):
                        yield [*label, "tile", turn, x, y, *verify(name, 0, x, y, tile, turn)]


if __name__ == "__main__":
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    save(
        "sensor",
        "grid compression view turn x y samples expected_phase upstream_phase upstream_defects upstream_nuc rewritten_readers",
        cases(),
    )
