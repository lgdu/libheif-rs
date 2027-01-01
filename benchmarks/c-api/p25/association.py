# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare tile order and completion order for alpha flags, keeping all pixels fixed."""
from itertools import product
from common import CODECS, LIBS, WORK, check, client
from geometry import prem
from records import save


def cases():
    for codec, flags in product(CODECS, ["pp", "ss", "ps", "sp"]):
        (WORK / "mixed.bin").write_bytes(prem(codec, flags).encode())
        for strict, chroma in product((0, 1), (99, 3, 11, 15)):
            reference = None
            for first in (-1, 0, 1):
                key = (codec, flags, strict, chroma, first)
                actual = []
                for side in LIBS:
                    pair = client(side, "association", "mixed.bin", f"420.{codec}.packet",
                                  f"420b.{codec}.packet", first, strict, chroma)
                    check(len(pair) == 2 and pair[0] == pair[1], key, side, pair)
                    entered, flag, warnings, planes = pair[0].strip().split(",")
                    if reference is None:
                        reference = planes
                    index = 0 if side == "rust" else max(0, first)
                    check(planes == reference and warnings == "0" and int(entered) == max(0, first)
                          and int(flag) == int(flags[index] == "p"), key, side, pair[0])
                    actual.append(flag)
                yield [*key, 2, *actual, int(actual[0] == actual[1]), reference]


if __name__ == "__main__":
    save("association", "codec flags strict chroma first_or_serial trials upstream rust same_flag planes", cases())
