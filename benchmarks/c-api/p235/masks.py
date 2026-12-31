# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep independent inline geometry readable when a mask group is absent."""

from struct import pack
from boxes import Directory
from common import CODECS, Comparison, OK, check, fnv, WORK, run


def masks(codec, targets, combined, count, implicit):
    d = Directory(codec)
    d.image(1)
    d.image(2)
    inline = bytes.fromhex("05fffe000100050003008362")
    side = 0 if implicit else 64
    ref = pack(">BhhHH", 4, 4, 5, side, side)

    def region(i, shapes):
        d.add(i, b"rgan", pack(">BBHHB", 0, 0, 64, 64, len(shapes)) + b"".join(shapes))
        d.link(b"cdsc", i, 1)

    region(3, [inline] + [ref] * count if combined else [inline])
    if not combined:
        region(4, [ref] * count)
    if targets is not None:
        d.link(b"mask", 3 if combined else 4, *targets)
    return d


def main():
    test = Comparison()
    raw = bytes.fromhex("8362")
    pixels = bytes(255 * ((raw[k // 8] >> (7 - (k % 8))) & 1) for k in range(15))
    for codec in CODECS:
        for combined in (False, True):
            for targets, count in (
                ((2,), 1),
                ((2, 2), 1),
                ((2, 2), 2),
                ((0,), 1),
                ((99,), 1),
                (None, 1),
                (None, 2),
                ((2,), 2),
            ):
                for implicit in (False, True):
                    tag = "-".join(map(str, targets)) if targets else "absent"
                    test.load(
                        codec,
                        f"{int(combined)}-{tag}-n{count}-zero{int(implicit)}",
                        masks(codec, targets, combined, count, implicit),
                    )
                    if targets and (targets[0] != 2 or len(targets) < count):
                        test.call("info", 0, expected="2/0")
                        continue
                    if targets is None and combined:
                        run(WORK / "make", "unlinked")
                    luma = test.raw(1)[-1].split(".")[-1]
                    for item in [3] if combined else [3, 4]:
                        row = test.call("masks", item)
                        expected = [OK, "3" if combined else "3 4", OK]
                        if item == 3:
                            expected += [f"inline.2.{fnv(raw)}.-2.1.5.3", f"{OK}.5.3.{fnv(pixels)}"]
                        if combined or item == 4:
                            dim = 0 if implicit and targets is None else 64
                            expected += [
                                f"ref.{2 if targets else 0}.4.5.{dim}.{dim}",
                                f"{OK}.64.64.{luma}" if targets else "5/2000",
                            ] * count
                        check(row == expected, test.case, row, expected)
    test.report("masks")


if __name__ == "__main__":
    main()
