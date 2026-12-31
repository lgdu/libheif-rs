# SPDX-License-Identifier: LGPL-3.0-or-later
"""Byte-level v4 fixtures shared by the RGB overlay, link and floating-point tests."""

from struct import pack, unpack_from
import numpy as np
from gamut import white, primaries, bradford, xyz, rgb
import lcms

D50 = np.array([0.9642, 1.0, 0.8249])
BLACK = np.array([0.00336, 0.0034731, 0.00287])


def matrix(p):
    return bradford(xyz(*white[p]), D50) @ rgb(p)


def tags(data):
    count = unpack_from(">I", data, 128)[0]
    items = [unpack_from(">4sII", data, 132 + 12 * i) for i in range(count)]
    return {a: data[s : s + length] for a, s, length in items}


def directory(header, records):
    n = len(records)
    payload = bytearray()
    table = bytearray()
    for name, data in records.items():
        off = 132 + 12 * n + len(payload)
        table += pack(">4sII", name, off, len(data))
        payload += data + bytes(-len(data) % 4)
    return (
        pack(">I", 132 + 12 * n + len(payload))
        + header[4:84]
        + bytes(44)
        + pack(">I", n)
        + table
        + payload
    )


def display(transform, extra=None):
    basis = lcms.profile(white[9], primaries[9], 1.0)
    records = {k: v for k, v in tags(basis).items() if k in (b"wtpt", b"desc", b"cprt")}
    return directory(basis, {**records, **transform, **(extra or {})})


def curves(gamma):
    return b"".join(b"para" + bytes(8) + pack(">I", int(round(v * 65536))) for v in gamma)


def table(p, gamma, reverse):
    # Encode the affine matrix in device->PCS (A2B0) or PCS->device
    # (B2A1) order. ICC v4 XYZ is 1.15, not full-range integer XYZ.
    factor = 65535 / 32768.0
    m = np.linalg.inv(matrix(p)) * factor if reverse else matrix(p) / factor
    fixed = np.rint(m * 65536).astype(">i4")
    content = curves([1.0] * 3) + fixed.tobytes() + bytes(12) + curves(gamma)
    tag = (
        (b"mBA " if reverse else b"mAB ")
        + bytes(4)
        + pack(">BBH5I", 3, 3, 0, 32, 80, 128, 0, 0)
        + content
    )
    return tag, fixed.astype(float) / 65536.0


def source(p, gamma):
    tag, m = table(p, gamma, False)

    def apply(values):
        pcs = (values**gamma @ m.T) * (65535 / 32768.0)
        return (pcs - BLACK) * D50 / (D50 - BLACK)

    return display({b"A2B0": tag}), apply


def target(p, gamma):
    tag, m = table(p, gamma, True)

    def apply(values):
        return np.clip((values * (32768 / 65535.0)) @ m.T, 0.0, 1.0) ** gamma

    return display({b"B2A1": tag}), apply
