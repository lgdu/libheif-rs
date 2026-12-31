# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reproject rays independently of libheif's five-value camera getter."""

from itertools import product
import numpy as np
from common import CODECS, LIBS, WORK, check, client, one, run, save

# Quaternion x,y,z = (1/8, -1/4, 1/4). The input has both a camera
# position and a world id. The Rust reader checks both on every file.
x, y, z = 0.125, -0.25, 0.25
w = (1.0 - x * x - y * y - z * z) ** 0.5
cross = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
pose = np.eye(3) + 2 * w * cross + 2 * cross @ cross
uv = np.mgrid[:64, :64].reshape(2, -1)
points = np.vstack((uv, np.ones(uv.shape[1])))


def load(name, expected):
    a, b = [np.array(one(side, "camera", "read", name), float) for side in LIBS]
    check(np.max(abs(a - b)) < 1e-12 and np.array_equal(a[:5], expected), name, a, b)
    proj, rot = np.fromstring(run("./camera-rs", name)[0], sep=" ").reshape(2, 3, 3)
    check(abs(a[5:] - rot.ravel()).max() < 1e-12)
    return proj, rot


def project(k, r, rays):
    pixels = k @ r.T @ rays
    check((pixels[2] > 0).all())
    return np.abs(pixels[:2] / pixels[2] - uv).max()


def check_case(src, fmt, tilt, turn):
    orig = "camera-input." + fmt
    client(src, "camera", "create", fmt, tilt, turn, orig)
    skew = tilt * 0.5
    K = np.array([[160, skew, 64], [0, 192, 48], [0, 0, 1]])
    crop = np.array([[1, 0, -28], [0, 1, -40], [0, 0, 1]])
    quarter = np.array([[0, 1, 0], [-1, 0, 63], [0, 0, 1]])
    ref = np.linalg.matrix_power(quarter, turn) @ crop @ K
    rays = pose @ np.linalg.solve(ref, points)
    run("./camera-rs", orig, "retain", "retained")
    # The nominal centred crop in the public getters is intentionally
    # distinct from the projection of actual stored pixel centres.
    for name in (orig, "retained"):
        k, r = load(name, [160, 192, 68, 40, skew])
        check(np.array_equal(k, ref) and abs(r - pose).max() < 1e-12)
        control = project(k, r, rays)
        check(control < 1e-10)
    for dst in CODECS:
        strict = one("rust", "camera", "strict", dst, orig, "unexpected")
        check(strict == ["4/0"] and not (WORK / "unexpected").exists())
        if tilt:
            run("./camera-rs", orig, "reject")
            yield [
                src,
                fmt,
                tilt,
                turn,
                dst,
                "",
                len(uv[0]),
                f"{control:.3e}",
                strict[0],
                "unsupported",
                "",
            ]
            continue
        for writer in LIBS:
            client(writer, "camera", "bake", dst, orig, "baked")
            run("./camera-rs", orig, "baked", "adjusted")
            k, r = load("adjusted", [192, 160, *ref[:2, 2], 0])
            err = project(k, r, rays)
            check(err < 1e-5, fmt, dst, err)
            yield [
                src,
                fmt,
                tilt,
                turn,
                dst,
                writer,
                len(uv[0]),
                f"{control:.3e}",
                strict[0],
                "q30",
                f"{err:.8e}",
            ]


if __name__ == "__main__":
    rows = (r for case in product(LIBS, CODECS, [0, 1], [1, 3]) for r in check_case(*case))
    save(
        "camera",
        "writer input skew_half turn output reencoder rays retained_max_px exact axes axes_max_px",
        rows,
    )
