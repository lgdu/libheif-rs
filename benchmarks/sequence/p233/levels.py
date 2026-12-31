#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Native resolution reconstruction against independent OpenJPH and libheif clients."""

from collections import Counter
from hashlib import sha256
from pathlib import Path
import sys

from measure import check, reference, run, write


def compare():
    for result in run("./make", "levels").stdout.decode().splitlines():
        name, d, shape = result.split()
        item = Path(name + ".j2k").read_bytes()
        check(item[:4] == bytes.fromhex("ff4fff51"), name)
        numbers = [int.from_bytes(item[i : i + 4], "big") for i in range(8, 40, 4)]
        w, h, x, y, tw, th, tx, ty = numbers
        check((w - x, h - y, tw, th) == (201, 167, 96, 72), numbers)
        check((x, y, tx, ty) == [(0, 0, 0, 0), (16, 12, 4, 3), (13, 9, 4, 3)][int(name[-1])], numbers)
        # Follow the signalled tile-part lengths, including the shortened edges.
        start = item.index(b"\xff\x90")
        pieces = []
        while item[start : start + 2] == b"\xff\x90":
            n = int.from_bytes(item[start + 6 : start + 10], "big")
            check(14 <= n <= len(item) - start, n)
            pieces.append((int.from_bytes(item[start + 4 : start + 6], "big"), item[start + 10]))
            start += n
        check(
            item[start:] == b"\xff\xd9"
            and sorted(pieces) == [(i, j) for i in range(9) for j in range(4)],
            name,
            pieces,
        )
        data = Path(f"{name}-{d}.planes").read_bytes()
        raw = run("./levels", name + ".j2k", d)
        got, below, above = raw.stderr.decode().split()
        check(got == shape, name, d, shape, raw.stderr)
        check(d != "0" or int(below) + int(above) == 0, name, d)
        check(data == raw.stdout, name, d, len(data), len(raw.stdout))
        status = ""
        if d == "0":
            c = reference(name, "J2K", "openjpeg", "raw")
            status = (
                c.stderr.decode().strip()
                if c.returncode
                else ("exact" if c.stdout == data else "different")
            )
        yield dict(
            case=name,
            discard=d,
            x=x,
            y=y,
            tile_x=tx,
            tile_y=ty,
            tiles=9,
            tile_parts=len(pieces),
            planes=shape,
            bytes=len(data),
            sha256=sha256(data).hexdigest(),
            openjph="exact",
            openjph_below=below,
            openjph_above=above,
            libheif=status,
        )


if __name__ == "__main__":
    rows = list(compare())
    check(len(rows) == 84)
    for row in rows:
        expected = ""
        if row["discard"] == "0":
            # Odd origin + odd extent shortens a subsampled component.
            expected = "decode 7/0" if row["case"] in {f"wave{i}-2" for i in (2, 3, 4, 5)} else "exact"
        check(row["libheif"] == expected, row)
    write(Path(sys.argv[1]), "levels", rows)
    print("HTJ2K", len(rows), Counter(r["libheif"] for r in rows if r["libheif"]))
