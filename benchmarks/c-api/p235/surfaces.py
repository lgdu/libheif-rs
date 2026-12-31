# SPDX-License-Identifier: LGPL-3.0-or-later
"""C component ownership, nearest-neighbor scaling and clipped area probes."""

import numpy as np
from common import CODECS, LIBS, WORK, OK, one, check, save, fnv


def retain():
    rows = []
    for codec in CODECS:
        src = f"420h.{codec}"
        a, b = [one(side, "surface", "retain", src) for side in LIBS]
        check(a == b and a[:9] == list("46") + ["10", "12", "10", "128", "128", "1", "1"], a, b)
        check(a[9] == fnv((WORK / "420h.yuv").read_bytes()[:8192]), src)
        v, u = np.indices((64, 64))
        check(a[10] == fnv(((13 + u * 571 + v * 19) % 4096).astype("<u2").tobytes()), src)
        rows.append((codec, *a))
    save(
        "retain",
        "codec id count y_bits custom_bits alpha_bits y_stride custom_stride y_live custom_live y data",
        rows,
    )


def scale():
    rows = []
    for sampling in (1, 2, 3):
        for depth in (8, 10, 12):
            for flags in (0, 1, 2, 4, 7):
                planes = []
                for side in LIBS:
                    a = one(side, "surface", "scale", sampling, depth, flags)
                    check(a[:4] == ["0", "0", "10/0", "0.0.0.0"], side, a)
                    data = (WORK / "scaled.raw").read_bytes()
                    planes.append(data)
                    start = 0
                    for k, ch in enumerate((0, 1, 2, 6)):
                        c, w, h, d, stride = map(int, a[4 + k].split("."))
                        step = 1 + int(depth > 8)
                        check(
                            (c, w, h, d)
                            == (
                                ch,
                                17 if k in (1, 2) and sampling != 3 else 33,
                                9 if k in (1, 2) and sampling == 1 else 17,
                                depth,
                            )
                            and stride >= w * step,
                            a,
                        )
                        v, u = np.indices((h, w))
                        expect = ((u * 127 // 33) * 7 + (v * 95 // 17) * 11 + 13 + k * 73) % (1 << depth)
                        actual = data[start : start + w * h * step]
                        check(
                            actual == expect.astype("u1" if depth == 8 else "<u2").tobytes(), a, k, side
                        )
                        start += len(actual)
                        rows.append((side, sampling, depth, flags, *a[:4], c, w, h, stride, fnv(actual)))
                    check(len(data) == start, a)
                check(planes[0] == planes[1], sampling, depth, flags)
    save(
        "scale",
        "side sampling depth flags premultiplied icc nclx_status nclx channel width height stride fnv",
        rows,
    )


def areas():
    rows = []
    for bits in (8, 10, 12):
        for x, y, w, h in [
            (0, 0, 64, 64),
            (1, 1, 18, 16),
            (53, 55, 17, 15),
            (51, 54, 19, 17),
            (50, 55, 18, 16),
            (63, 63, 2, 4),
        ]:
            args = x, y, w, h, bits
            control = None
            for extra in (0, 1):
                for side in LIBS:
                    r = one(side, "surface", "area", *args, extra)
                    if extra and side == "upstream":
                        check(r == ["4/0"], args, r)
                        rows.append((*args, extra, side, r[0], "", "", "", ""))
                        continue
                    check(r[:4] == [OK, "1", str(extra * 4), str(3 + extra)], args, r)
                    data = (WORK / "area.raw").read_bytes()
                    if control is None:
                        control = data
                    check(data == control, side, r, args)
                    stride = digest = ""
                    if extra:
                        key, width, height, precision, stride = map(int, r[4].split("."))
                        check((key, width, height, precision) == (4, w, h, 16) and stride >= 2 * w, r)
                        v, u = np.indices((h, w))
                        expected = np.where(
                            (x + u < 64) & (y + v < 64), 13 + (u + x) * 571 + (v + y) * 19, 0
                        )
                        packed = (WORK / "component.raw").read_bytes()
                        check(packed == expected.astype("<u2").tobytes(), args, r)
                        digest = fnv(packed)
                    rows.append(
                        (*args, extra, side, r[0], " ".join(r[4 + extra :]), stride, fnv(data), digest)
                    )
    save("areas", "x y width height depth extra side result planes custom_stride yuv custom", rows)


if __name__ == "__main__":
    retain()
    scale()
    areas()
