# SPDX-License-Identifier: LGPL-3.0-or-later
"""Rebinding selects the new document for lookups, never for existing handles."""
from itertools import product

from common import CODECS, LIBS, WORK, check, fnv, one
from records import save

INPUTS = ("file", "copy", "borrow", "callback")


def cases():
    for codec, order, first, second in product(CODECS, (0, 1), range(4), range(4)):
        files = ("420", "420b")[::1 - order * 2]
        a, b = [fnv((WORK / (s + ".yuv")).read_bytes()) for s in files]
        check(a != b)
        for side in LIBS:
            row = one(side, "epochs", *(f"{s}.{codec}" for s in files), first, second)
            want = [a, b, "2/0", a, b, a] if side == "rust" else [b, b, "2/0", a, a, a]
            check(row == want, codec, order, first, second, side, row, want)
            yield codec, order, INPUTS[first], INPUTS[second], side, a, b, *row


if __name__ == "__main__":
    save("epochs", "codec order first second library source replacement old current failed old_after second_after retry", cases())
