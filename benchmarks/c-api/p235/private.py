# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay both registration orders and verify reflection, stored value and callback count."""

import csv
from itertools import product
from common import WORK, LIBS, check, save


def compare():
    columns = "format first api parameter default bounded minimum maximum choices generic input status stored forwarded"
    tables = []
    for side in LIBS:
        with (WORK / side / "private.txt").open(newline="") as data:
            tables.append(list(csv.reader(data)))
    check(
        len(tables[0]) == 560 and tables[0] == tables[1],
        next(((x, y) for x, y in zip(*tables) if x != y), None),
    )
    pending = set(
        product(
            ("1", "4"),
            ("0", "1"),
            ("1", "4"),
            ("0", "1"),
            ("window", "level", "bucket", "weight", "tile", "mode"),
        )
    )
    seen = set()
    rejected = 0
    last = {}
    for row in tables[0]:
        f, order, api, key, default, bounded, lo, hi, n, gen, arg, status, stored, calls = row
        seen.add((f, order, api, gen, key))
        check(default == str(int(api == "1" or key in ("level", "weight", "mode"))), row)
        vals = (-4, 0, 5) if api == "1" else (9, 10, 19)
        if key in ("window", "level", "bucket", "weight"):
            limited = key in ("window", "bucket")
            discrete = key in ("level", "bucket")
            check((bool(int(bounded)), int(n)) == (limited, 3 if discrete else 0), row)
            check((int(lo), int(hi)) == ((vals[0], vals[2]) if limited else (-91, -92)), row)
            legal = (not limited or vals[0] <= int(arg) <= vals[2]) and (
                not discrete or int(arg) in vals
            )
            ref = (f, order, api, key)
            check(stored == (arg if legal else last.get(ref, str(vals[1]))), row)
            last[ref] = stored
        else:
            legal = True
            check(stored == ("0" if key == "tile" and gen == "1" and arg == "2" else arg), row)
        check((status, calls) == (("0/0", "1") if legal else ("5/2006", "0")), row)
        rejected += not legal
    check(seen == pending and rejected == 144, rejected, pending - seen)
    save("private", columns, tables[0])


if __name__ == "__main__":
    compare()
