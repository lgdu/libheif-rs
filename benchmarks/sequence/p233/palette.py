#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Signed raw indices, JP2 palette controls, HEIF component order and alpha."""

import sys
from pathlib import Path
from hashlib import sha256
from struct import pack, unpack

from measure import check, reference, run, write

VALUES = {
    "indices": [1, 2, 0, 1, 0],
    "high": [1, 3, 0, 1, 2],
    "signed": [2, 0, 1, 1, 2],
    "negative": [-1, 0, 1, 2, 0],
    "both": [-3, 0, 1, 2, 3],
}
# Canonical signed numeric values in R,G,B,A order.
RGBA = [(2, 1, -1, 0), (-1, -1, 0, 31), (-32768, -512, -1, 17)]
BITS = [16, 10, 1, 5]
PIXELS = 33 * 16


def box(name, body):
    return pack(">I4s", 8 + len(body), name) + body


def jp2(packet, alpha):
    # Rebuild an equivalent JP2 file in canonical output order from the
    # independently specified numbers. No HEIF metadata is copied across.
    ihdr = pack(">IIH4B", 16, 33, 1, packet[42], 7, 0, 0)
    palette = pack(">HB4B", 3, 4, 143, 137, 128, 4)
    for r, g, b, a in RGBA:
        palette += pack(">hHBB", r, g & 1023, b & 1, a)
    cmap = b"".join(pack(">HBB", 0, 1, i) for i in range(4))
    cdef = pack(">H", 4) + b"".join(
        pack(">HHH", i, 0 if i < 3 else alpha, (i + 1) % 4) for i in range(4)
    )
    header = (
        box(b"ihdr", ihdr)
        + box(b"colr", pack(">BBBI", 1, 0, 0, 16))
        + box(b"pclr", palette)
        + box(b"cmap", cmap)
        + box(b"cdef", cdef)
    )
    return (
        box(b"jP  ", b"\r\n\x87\n")
        + box(b"ftyp", b"jp2 \0\0\0\0jp2 ")
        + box(b"jp2h", header)
        + box(b"jp2c", packet)
    )


def samples(data):
    return unpack(f"={len(data) // 4}i", data)


def packed(values):
    return b"".join(
        (value % 2 ** BITS[i // PIXELS]).to_bytes((BITS[i // PIXELS] + 7) // 8, "little")
        for i, value in enumerate(values)
    )


def cases():
    rows = run("./make", "palette").stdout.decode().splitlines()
    check(len(rows) == 30)
    for line in rows:
        name, depth, alpha, case, sign, strict = line.split()
        indices = tuple(VALUES[case][(i // 33 + 2 * i) % 5] for i in range(PIXELS))
        count = sum(not 0 <= i < 3 for i in indices)
        signed = case in ("signed", "negative", "both")
        check(sign == str(signed).lower() and strict == str(count == 0).lower(), name)
        raw = run("./openjpeg", "j2k", name + ".j2k")
        check(
            samples(raw.stdout) == indices and raw.stderr.decode().strip() == f"{depth}.{int(signed)}.0",
            name,
        )
        planes = tuple(RGBA[min(2, max(i, 0))][c] for c in range(4) for i in indices)
        expected = packed(planes)
        check(Path(name + ".planes").read_bytes() == expected, name)
        Path("control.jp2").write_bytes(jp2(Path(name + ".j2k").read_bytes(), int(alpha)))
        control = run("./openjpeg", "jp2", "control.jp2")
        decoded = samples(control.stdout)
        check(packed(decoded) == expected, name, control.stderr, decoded[:6])
        references = {}
        for plugin in ("openjpeg", "ffmpeg"):
            heif = reference(name, "J2K", plugin, "raw")
            desc = heif.stderr.decode().strip()
            references["libheif_" + plugin] = desc
        yield dict(
            file=name,
            index_bits=depth,
            index_signed=int(signed),
            alpha=alpha,
            strict=strict,
            clamped=count,
            index_equal=PIXELS,
            plane_equal=4 * PIXELS,
            jp2_codes_equal=4 * PIXELS,
            jp2_reinterpret=sum(x != y for x, y in zip(decoded, planes, strict=True)),
            jp2_info=control.stderr.decode().strip(),
            plane_sha256=sha256(expected).hexdigest(),
            **references,
        )


if __name__ == "__main__":
    write(Path(sys.argv[1]), "palette", cases())
    print("Signed JP2/HEIF palettes and separate alpha, 30 cases checked")
