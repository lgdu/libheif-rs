# SPDX-License-Identifier: LGPL-3.0-or-later
"""Exercise explicit AVIF branding via the stock C++ APIs and strict libavif decoding."""

import os
from boxes import part
from common import WORK, LIBS, OK, check, save, one, run, fnv
from io import BytesIO
import subprocess
import numpy as np


def pixels(w, h, b, m, sub):
    planes = []
    for k in (0, 1, 2, 6):
        d = b if k != 6 else m
        if not d:
            continue
        step = 2 if k in (1, 2) and sub else 1
        y, x = np.indices(((h + step - 1) // step, (w + step - 1) // step))
        unit = 64 // step
        v = (x % unit * 57 + y % unit * 39 + k * 55 + (x // unit + 2 * (y // unit)) * 193) % (1 << d)
        raw = v.astype("u1" if d == 8 else "<u2").tobytes()
        planes.append((k, v.shape[1], v.shape[0], d, raw))
    return planes


def verify(w, h, b, m, sub):
    planes = pixels(w, h, b, m, sub)
    data = subprocess.check_output(["./avif", "sel.avif", "--pixels"], cwd=WORK, timeout=15)
    src = BytesIO(data)
    check(src.readline() == f"{w},{h},{int(bool(m))},0\n".encode(), w, h)
    for k, c, r, b, raw in planes:
        check(src.readline() == f"{k},{c},{r},{b}\n".encode(), k)
        check(src.read(len(raw)) == raw, k, c, r, b)
    check(src.read() == b"", "tail")
    return sum(len(p[-1]) for p in planes)


def brand(side, mode, w, h, b, m, sub):
    path = "sel.avif"
    env = dict(
        os.environ, LD_LIBRARY_PATH=f"{LIBS[side]}:{os.environ['LD_LIBRARY_PATH']}", LD_BIND_NOW="1"
    )
    run("./grid", "branded-" + mode, path, w, h, b, m, 1, sub, env=env)
    d = (WORK / path).read_bytes()
    lib = run("./avif", path)
    result = [one(s, "probe", path, "decode", 0, 0, 0, 99, 99) for s in LIBS]
    return d, lib, result


def matrix(observe=None):
    rows = []
    for side in LIBS:
        for mode in ("batch", "incremental", "padded"):
            for case in [
                (128, 128, 10, 10, 0),
                (123, 119, 10, 0, 0),
                (123, 119, 8, 8, 0),
                (123, 119, 10, 10, 0),
                (123, 119, 12, 12, 0),
                (126, 122, 10, 10, 1),
                (65, 65, 10, 10, 1),
                (123, 119, 8, 10, 0),
                (123, 119, 10, 12, 0),
                (123, 119, 12, 10, 0),
            ]:
                w, h, b, m, sub = case
                d, (lib,), result = brand(side, mode, *case)
                path = "sel.avif"
                brands = part(d, b"ftyp")
                check(brands[:4] == b"avif" and b"avif" in brands[8:], case, brands)
                a, z = result
                check(a == z and a[:2] == [OK, OK] and a[3] == OK, case, a, z)
                # Grid writers describe different visible sizes for short input,
                # but the original never pads these packets in either mode.
                short = side == "upstream" and mode != "padded" and w != 128
                check(a[5] == ("2/118" if short else OK), side, mode, case, a)
                ids = [one(s, "probe", path, "info", 0) for s in LIBS]
                check(ids[0] == ids[1], case, ids)
                primary = int(ids[0][2])
                for x, y in ((0, 0), (1, 1)):
                    old, new = [one(s, "probe", path, "tile444", primary, x, y) for s in LIBS]
                    check(
                        old == new and old[3] == ("2/129" if short and x else OK),
                        side,
                        mode,
                        case,
                        old,
                        new,
                    )
                native = "-"
                if not short:
                    raw = b"".join(p[-1] for p in pixels(*case))
                    native = fnv(raw)
                    for reader in LIBS:
                        info = one(reader, "probe", path, "decode", 0, 1, 0, 99, 99, "native")
                        check(
                            a == info and raw == (WORK / "native").read_bytes(), side, mode, case, info
                        )
                if lib.startswith("Invalid image grid: Grid image contains mismatched tiles"):
                    check(short, case, lib)
                    status = "short"
                elif lib.startswith("Invalid image grid: Grid image width"):
                    check(sub and w == 65, case, lib)
                    status = "alignment"
                elif lib.startswith("Invalid image grid: Alpha plane dimensions"):
                    check(not short and m and m != b, case, lib)
                    status = "depth"
                else:
                    check(
                        not short
                        and not (sub and w % 2)
                        and m in (0, b)
                        and lib == f"{w}x{h},{b},{int(bool(m))},0",
                        case,
                        lib,
                    )
                    verify(*case)
                    status = "exact"
                if observe:
                    observe((side, mode, *case), d, status, lib)
                rows.append([side, mode, *case, a[2], a[5], native, status])
    save("branded", "writer mode width height bits alpha sub420 geometry both_c pixels libavif", rows)


if __name__ == "__main__":
    matrix()
