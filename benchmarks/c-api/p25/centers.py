# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare original sensor metadata and display coordinates on the same file."""
from itertools import permutations, product
import os
from pathlib import Path
from struct import pack

import numpy as np
from common import LIBS, WORK, check, client, one, run
from coordinates import move
from records import save
from sensor import expected, raw

REFERENCES = [(16, 12), (9, 7)]


def points(w, h):
    return [(x, y) for y in range(h) for x in range(w)] + [(-1, -2), (w, h+1)]


def annotate(w, h):
    data = points(w, h)
    return pack(">HHHB", 0, w, h, len(data)) + b"".join(pack(">Bhh", 0, *p) for p in data)


def arrays(rows):
    return np.array([list(map(float, row.split())) for row in rows])


def measured(filename, ids):
    first, second = (arrays(client(side, "centers", filename)) for side in LIBS)
    rust = arrays(run("./centers-rs", filename))
    np.testing.assert_allclose(first, second, atol=1e-11, rtol=0)
    np.testing.assert_allclose(first, rust[:, :5], atol=1e-11, rtol=0)
    # Infer the display-to-sensor basis from three actual adjacent pixels
    # in the transformed raster. Transpose this orthonormal signed basis
    # to map sensor sites back to display coordinates.
    y, x = np.divmod(ids, 16)
    sensor = np.stack((x, y), axis=-1)
    base = sensor[0, 0]
    basis = np.stack((sensor[0, 1] - base, sensor[1, 0] - base))
    np.testing.assert_array_equal(basis @ basis.T, np.eye(2))
    values = []
    for item, (w, h) in enumerate(REFERENCES, 2):
        data = rust[rust[:, 0] == item, 1:]
        coords = np.array(points(w, h))
        np.testing.assert_array_equal(data[:, :2], coords)
        for offset, column in [(0., 4), (0.5, 6)]:
            stored = (coords + offset) * [16, 12] / [w, h] - offset
            want = (stored - base) @ basis.T
            np.testing.assert_allclose(want, data[:, column:column+2], atol=1e-11, rtol=0)
        if item == 2:
            np.testing.assert_array_equal(data[ids, 6:8], np.indices(ids.shape)[::-1].transpose(1, 2, 0))
        different = lambda a, b: int((np.abs(a-b) > 1e-11).any(axis=1).sum())
        values.extend([len(coords), different(data[:, 2:4], data[:, 4:6]),
                       different(data[:, 4:6], data[:, 6:8])])
    return values


def cases():
    LIBS["upstream"] = Path(os.environ["P235_UNC"])
    annotations = [annotate(*size) for size in REFERENCES]
    name = "centers.heif"
    raw_table = expected(raw, 0)
    for method, left, top in [("raw", 0, 1), ("deflate", 2, 0), ("zlib", 1, 3), ("brotli", 3, 2)]:
        original = (WORK / f"sensor-4-{method}.heif").read_bytes()
        for ops, turn, axis in product(permutations("CMR"), range(4), range(2)):
            label = (method, left, top, "".join(ops), turn, axis)
            data, ids = move(original, ops, turn, axis, left, top, annotations)
            (WORK / name).write_bytes(data)
            display = expected(ids, turn)
            for side in LIBS:
                samples = [[part.strip() for part in one(side, "sensor", name, mode, -1, -1)]
                           for mode in (1, 0)]
                stored, visible = samples
                check(stored == raw_table, label, side, "raw", stored[:3], stored[4:8])
                check(visible[:4] == display[:4], label, side, "pixels")
                if side == "rust":
                    check(visible == display, label, side, "display metadata")
                else:
                    check(visible[5:] == raw_table[5:], label, side, "sensor metadata")
            yield [*label, raw.size, ids.size, *measured(name, ids)]


if __name__ == "__main__":
    save("centers", "compression left top order turn axis stored display native_points "
         "native_legacy_difference native_center_difference scaled_points scaled_legacy_difference "
         "scaled_center_difference", cases())
