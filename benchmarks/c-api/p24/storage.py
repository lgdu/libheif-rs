#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare dedicated setters and reopen alternating uncompressed and mask files."""
from hashlib import sha256
import os
from pathlib import Path

from common import LIBS, OK, WORK, check, client, one
from panels import save


def raster(chroma, bits):
    data = bytearray()
    for channel in range(3 if chroma else 1):
        w = 16 if channel and chroma != 3 else 32
        h = 12 if channel and chroma == 1 else 24
        for y in range(h):
            for x in range(w):
                v = (x * 893 + y * 203 + channel * 251 + 9) % (1 << bits)
                data.extend(v.to_bytes((bits + 7) // 8, "little"))
    return bytes(data)


def main():
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    rows = []
    for side in LIBS:
        for line in client(side, "storage", side):
            writer, name, sampling, depth, enabled, q, l, status, path = line.split(",")
            check(writer == side and (q, l, status) == (OK, OK, OK), line)
            raw = raster(int(sampling), int(depth))
            for reader in LIBS:
                out = WORK / "storage.raw"
                out.unlink(missing_ok=True)
                row = one(reader, "probe", path, "decode", 0, 0, 0, 99, 99, out)
                if (writer == reader == "upstream" and depth == "16" and sampling in ("1", "2")):
                    check(len(row) == 6 and row[5] == "4/3002" and not out.exists(), path, row)
                    result = row[5]
                else:
                    check(len(row) == 9 and row[5] == OK, path, reader, row)
                    check(out.read_bytes() == raw, path, reader, row)
                    result = "exact"
                rows.append((writer, name, sampling, depth, enabled, q, l, status,
                             reader, result, sha256(raw).hexdigest()))
    check(len(rows) == 136, len(rows))
    save("storage", "writer encoder chroma bits enabled quality lossless write reader pixels source_sha256", rows)


if __name__ == "__main__":
    main()
