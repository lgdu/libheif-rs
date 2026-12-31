# SPDX-License-Identifier: LGPL-3.0-or-later
"""Relocate directory entries only, so the XY-only oracle can read each slice."""
import os
from pathlib import Path
from struct import unpack_from

from boxes import part
from common import CODECS, LIBS, WORK, check, client
from panels import save


def select(data, alpha, planes, z):
    iloc = part(part(data, b"meta")[4:], b"iloc")
    check(unpack_from(">IHH", iloc) == (0, 0x4440, 1 + alpha))
    out = bytearray(data)
    for k in range(alpha + 1):
        i, ref, base, count, offset, size = unpack_from(">HHIHII", iloc, 8 + k * 18)
        check((i, ref, count, offset) == (k + 1, 0, 1, 0))
        check(unpack_from(">I", data, base)[0] == 16 * planes <= size)
        src = base + 16 * z
        out[base:base + 16], out[src:src + 16] = data[src:src + 16], data[base:base + 16]
    return out


def main():
    LIBS.update(upstream=Path(os.environ["P235_X"]), rust=WORK / "exp")
    rows = []
    for codec in CODECS:
        for axes, planes in [(0, 1), (1, 2), (2, 6), (8, 6)]:
            for alpha in (0, 1):
                def invoke(lib, z):
                    check(client(lib, "slices", codec, axes, alpha, z) == ["ok"])

                invoke("rust", -2)
                data = (WORK / "volume.heif").read_bytes()
                selected = WORK / "selected.heif"
                selected.write_bytes(data)
                invoke("rust", -1)
                for z in range(planes):
                    selected.write_bytes(select(data, alpha, planes, z))
                    invoke("upstream", z)
                    rows.append((codec, axes, alpha, z, 2, "xy" if z == 0 else "directory-swap",
                                 "exact", "exact"))
    check(len(rows) == 60)
    save("slices", "codec axes alpha slice tiles original_access original rust", rows)


if __name__ == "__main__":
    main()
