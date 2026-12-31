# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check stored layer signals with the C API. Validate the additional ICC
renderer in the D50 PCS with both a numerical reference and Little CMS."""

from common import CODECS, LIBS, OK, WORK, fnv, run, one, save, check
from profile_data import source, target, matrix, lcms, np

profileA, xa = source(11, [2.0, 2.25, 2.5])
profileB, xb = source(9, [1.75, 2.0, 2.125])
out, outf = target(12, [0.5, 0.625, 0.75])


def setup():
    for name, p in [("source-a", profileA), ("source-b", profileB), ("output", out)]:
        (WORK / (name + ".icc")).write_bytes(p)
    files = []
    y, x = np.indices((64, 64))
    for i in range(3):
        alpha = (x * (i + 1) * 17 + 3 * y + 53 * i) % 256
        rgb = np.stack([(x * 2 + y * k * 19 + 41 * i + 97 * k) % 256 for k in (1, 2, 3)], 2)
        if i == 1:
            rgb = (rgb * alpha[:, :, None] + 127) // 255
        data = np.dstack((rgb, alpha)).astype("u1")
        data.tofile(WORK / f"src{i}.rgba")
        files.append(data)
    return files


def combine(dst, src, x, y):
    h, w = dst.shape[:2]
    u, v = max(0, x), max(0, y)
    bottom = min(h, y + src.shape[0])
    right = min(w, x + src.shape[1])
    block = src[v - y : bottom - y, u - x : right - x]
    dst[v:bottom, u:right] = block + dst[v:bottom, u:right] * (1 - block[:, :, 3:])


def reference(files, h, little=False):
    layers = []
    for i, pixels in enumerate(files):
        a = pixels[:, :, 3:] / 255.0
        code = pixels[:, :, :3].astype(np.int64)
        den = np.maximum(pixels[:, :, 3:].astype(np.int64), 1) if i == 1 else 255
        rgb = ((2 * code * 65535 + den) // (2 * den)) / 65535.0
        if little:
            code = lcms.transform(
                profileA if i == 1 else profileB, lcms.xyz_profile(), rgb, 0, True, dst_fmt=lcms.XYZ_FLT
            ).astype(float)
        else:
            code = (xa if i == 1 else xb)(rgb)
        layers.append(np.dstack((code * a, a)))
    inner = np.zeros((64, 65, 4))
    middle = np.zeros((60, 64, 4))
    dst = np.zeros((72, 69, 4))
    combine(inner, layers[2], 1, -3)
    combine(middle, layers[1], -1, -2)
    combine(middle, inner, -2, 1)
    combine(dst, layers[0], 2, 0)
    combine(dst, middle, -3, 5)
    a = dst[:, :, 3:]
    pcs = dst[:, :, :3] / (np.where(a > 0, a, 1.0) * h)
    rgb = (
        lcms.transform(lcms.xyz_profile(), out, pcs, 1, True, src_fmt=lcms.XYZ_FLT)
        if little
        else outf(pcs)
    )
    signed = pcs @ np.linalg.inv(matrix(9)).T
    clamped = (signed < 0).any(axis=2) | (signed > 1).any(axis=2)
    return np.floor(np.clip(np.dstack((rgb, a)), 0, 1) * 65535 + 0.5).astype("<u2"), int(clamped.sum())


def main():
    files = setup()
    rows = []
    for c in CODECS:
        run("./blend", c)
        f = "overlay." + c
        for i in range(1, 10):
            data = (profileA if i % 2 else profileB) if i <= 6 else b""
            for side in LIBS:
                check(one(side, "probe", f, "icc", i) == [OK, str(len(data)), fnv(data)], c, i, side)
        for op in ("serial", "parallel"):
            views = [one(side, "probe", f, op, 0, 0, 0, 1, 11) for side in LIBS]
            check(views[0] == views[1] and views[0][5] == OK, c, views)
        for h in (1, 2):
            rust = np.fromfile(WORK / f"blend-{h}.rgba", "<u2").reshape(72, 69, 4)
            zeros = rust[:, :, 3] == 0
            check(zeros.any() and not rust[zeros].any())
            for little in (False, True):
                ref, signed = reference(files, h, little)
                diff = np.abs(rust.astype(int) - ref)
                check(
                    signed > 0 and diff.max() <= int(little) and not diff[:, :, 3].any(),
                    c,
                    h,
                    little,
                    diff.max(),
                    np.unravel_index(diff.argmax(), diff.shape),
                )
                rows.append(
                    [
                        c,
                        h,
                        "lcms" if little else "xyz",
                        9,
                        int(zeros.sum()),
                        signed,
                        int(np.sum(diff[:, :, :3] != 0)),
                        diff[:, :, :3].max(),
                        diff[:, :, 3].max(),
                        fnv(rust.tobytes()),
                    ]
                )
    save(
        "blend",
        "codec headroom reference items transparent outside_bt2020 different_rgb max_rgb max_alpha output",
        rows,
    )


if __name__ == "__main__":
    main()
