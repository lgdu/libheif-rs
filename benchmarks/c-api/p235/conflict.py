# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent writer, ordered grid selections, and a sample-level reference."""

from functools import lru_cache
from pathlib import Path
from struct import pack
import os
from common import LIBS, WORK, OK, one, save, check, fnv


@lru_cache(None)
def planes(rgb, variant, n):
    size = 16 if n != 4 else 32
    parts = [OK]
    for c in range(3 if rgb else 2):
        choice = variant if c == 1 and n == 1 else 0
        kind = (4 if rgb else 8) + c if choice != 5 else 10
        fmt = choice if choice <= 3 else 0
        bits = 64 if choice == 2 else 16 if choice == 4 else 32
        raw = bytearray()
        for y in range(size):
            for x in range(size):
                tile = n if n != 4 else y // 16 * 2 + x // 16
                k = 1000 * tile + 100 * c + 16 * (y % 16) + x % 16
                if fmt == 2:
                    raw += pack("<ff", k / 16, -k / 32)
                elif fmt == 1:
                    raw += pack("<f", k / 16)
                else:
                    raw += k.to_bytes(bits // 8, "little")
        parts.append(f"{c + 1}:{kind}:{fmt}:{bits}:{size}x{size}:{fnv(raw)}")
    return " ".join(parts)


def cases():
    for rgb in (True, False):
        for variant in range(5 if rgb else 6):
            name = f"conflict-{int(rgb)}-{variant}.heif"
            check(one("upstream", "conflict", "write", name, 10 * rgb + variant) == [OK])
            check((WORK / name).stat().st_size > 1024)
            code = ["", "2/118", "2/118", "2/118", "2/132", "2/127"][variant]
            for order in ("0123140", "102341", "41012", "30142", "4", "1"):
                a, b = [one(s, "conflict", "read", name, order) for s in LIBS]
                check(a[:2] == b[:2] == [OK, OK] and len(a) == len(b) == 2 + len(order))
                conflict_first = order.startswith("1")
                for idx, q in enumerate(order):
                    n = int(q)
                    expected = (
                        code
                        if variant and (n == 4 or ((n == 1) != conflict_first))
                        else planes(rgb, variant, n)
                    )
                    ref, actual = a[idx + 2], b[idx + 2]
                    check(
                        actual == expected and ref == (expected if rgb else "4/3002"),
                        name,
                        order,
                        q,
                        ref,
                        actual,
                        expected,
                    )
                    yield [
                        "rgb" if rgb else "depth-disparity",
                        variant,
                        order,
                        idx,
                        n,
                        ref.split()[0],
                        actual.split()[0],
                        int(actual == ref),
                        len(actual.split()) - 1,
                    ]


if __name__ == "__main__":
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    save("conflict", "kind variant order step index upstream rust equal verified_components", cases())
