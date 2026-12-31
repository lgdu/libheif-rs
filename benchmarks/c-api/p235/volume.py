# SPDX-License-Identifier: LGPL-3.0-or-later
"""The public 2-D tile entry points address plane zero of a larger volume."""

import math
import os
from pathlib import Path
from struct import pack
from boxes import Directory, aux, ispe, pixi
from common import ALPHA, CODECS, LIBS, OK, SAMPLES, WORK, Comparison, atom, check, run


def tiled(codec, axes, transparent):
    d = Directory(codec)
    kind, conf, _, _ = SAMPLES[codec]
    for i, name in enumerate(("420", "g8") if transparent else ("420",), 1):
        n = math.prod(axes) * 4
        cfg = (WORK / f"{name}.{codec}.config").read_bytes()
        packet = (WORK / f"{name}.{codec}.packet").read_bytes()
        alt = (WORK / f"420b.{codec}.packet").read_bytes() if i == 1 else packet
        if i == 1:
            check((WORK / f"420b.{codec}.config").read_bytes() == cfg, codec)
        table = bytearray()
        payload = bytearray()
        for j in range(n):
            part = alt if j == n - 1 or j % 7 == 2 else packet
            table.extend(pack(">II", 8 * n + len(payload), len(part)))
            payload.extend(part)
        channels = pixi(8, 8, 8) if i == 1 else pixi(8)
        tilc = atom(
            b"tilC",
            pack(">III4sB", 24, 64, 64, kind, len(axes)),
            b"".join(pack(">I", a) for a in axes),
            b"\x02",
            atom(conf, cfg),
            channels,
        )
        d.add(
            i,
            b"tili",
            bytes(table + payload),
            [tilc, ispe(123, 119), channels] + ([aux(ALPHA)] if i == 2 else []),
            essential=[0, 1],
        )
        if i == 2:
            d.link(b"auxl", 2, 1)
    return d.encode(False)


def main():
    LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    test = Comparison()
    for codec in CODECS:
        for axes in [(), (2,), (2, 3), (2, 1, 1, 1, 1, 1, 1, 2)]:
            for alpha in (0, 1):
                case = "x".join(map(str, (2, 2, *axes))) + ("-alpha" if alpha else "")
                test.load(codec, case, tiled(codec, axes, alpha))
                check(test.call("info", 0)[2:] == ["1", "1", "1 2" if alpha else "1"], case)
                n = 4 * math.prod(axes)
                check(test.call("decode", 1, 0, 0, 99, 99)[-1] == "4/0", case)
                layout = ".".join(map(str, (2, 2, 64, 64, 123, 119, len(axes), *axes)))
                records = []
                for x, y in ((0, 0), (0, 1), (1, 1), (1, 0)):
                    pixels = test.call("tile", 1, x, y, n)
                    check(
                        pixels[:4] == [OK, OK, layout, OK] and len(pixels[-1].split()) == 3 + alpha,
                        pixels,
                    )
                    records.append(pixels[-1])
                check(records[0] != records[1], case)
                test.call(
                    "tile",
                    1,
                    0,
                    0,
                    n - 1,
                    difference=lambda a, b: a == [OK, OK, layout, OK, records[0]]
                    and b == [OK, "6/1000"],
                )
                run("./make", "volume")
                test.load(codec, case + "-edit", (WORK / "edited.bin").read_bytes())
                check(test.call("tile", 1, 0, 0)[-1] == records[1], case)
                check(test.call("tile", 1, 1, 1)[-1] == records[2], case)
    test.report("volume")


if __name__ == "__main__":
    main()
