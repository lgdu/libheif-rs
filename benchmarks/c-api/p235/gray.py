# SPDX-License-Identifier: LGPL-3.0-or-later
"""Gray XYZ inputs and reverse luminance. Use native Y so a C RGB conversion cannot obscure profile errors."""

from common import CODECS, WORK, check, run, LIBS, one, OK, atom, save
from profile_data import directory
from device import evaluate, codes
from boxes import Directory, layer
import lcms
from profile_data import matrix, tags
import numpy as np


def gray_profile(gamma):
    new = lcms.use("CreateGrayProfile", lcms.Ptr, lcms.Ptr, lcms.Ptr)
    w = (lcms.Float * 3)(0.3127, 0.329, 1.0)
    curve = lcms.build_gamma(None, gamma)
    check(curve)
    try:
        profile = new(w, curve)
        check(profile)
        try:
            return lcms.as_bytes(profile)
        finally:
            lcms.close(profile)
    finally:
        lcms.free_curve(curve)


GRAY_FLT = 1 << 22 | 3 << 16 | 1 << 3 | 4


def gray_words(c, p, i):
    codes.tofile(WORK / "colors.rgb")
    (WORK / "device.icc").write_bytes(p)
    run("./device", c, "gray", "device.icc", i)
    linear = np.fromfile(WORK / "colors.f64", "<f8").reshape(-1, 3)
    output = np.fromfile(WORK / "colors.out", "<u2")
    x = codes.astype(float) / 65535.0
    ref = (
        lcms.transform(p, lcms.xyz_profile(), x[:, :1], i, True, src_fmt=GRAY_FLT, dst_fmt=lcms.XYZ_FLT)
        @ np.linalg.inv(matrix(9)).T
    )
    dst = lcms.transform(
        lcms.xyz_profile(),
        p,
        x @ matrix(9).T,
        i,
        True,
        src_fmt=lcms.XYZ_FLT,
        dst_fmt=GRAY_FLT,
        channels=1,
    )
    return np.max(np.abs(linear - ref) * 65535.0), np.max(
        abs(output - np.rint(dst.astype(float).ravel() * 65535.0))
    )


def gray_file(c, p, i, b):
    d = Directory(c)
    layer(d, 1, f"g{b}", atom(b"colr", b"prof", p))
    f = d.encode()
    (WORK / "gray.heif").write_bytes(f)
    src = []
    for side in LIBS:
        result = one(side, "probe", "gray.heif", "serial", 0, 0, 0, 99, 99, "gray.rgb")
        check(result[5] == OK, result)
        src.append((WORK / "gray.rgb").read_bytes())
    check(src[0] == src[1])
    x = np.frombuffer(src[0], "u1" if b == 8 else "<u2").reshape(-1, 1)
    check(len(x) == 4096)
    x = np.rint(x[:, :1].astype(float) * 65535.0 / ((1 << b) - 1)) / 65535.0
    ref = (
        lcms.transform(p, lcms.xyz_profile(), x, i, True, src_fmt=GRAY_FLT, dst_fmt=lcms.XYZ_FLT)
        @ np.linalg.inv(matrix(9)).T
    )
    y = evaluate(c, "embedded", f, t=i)
    return abs(y - np.rint(np.clip(ref, 0.0, 1.0) * 65535.0)).max()


def exercise():
    profile = gray_profile(2.2)
    for c in CODECS:
        for alt in [
            profile[:20] + b"Lab " + profile[24:],
            profile[:12] + b"link" + profile[16:],
            directory(profile, {k: v for k, v in tags(profile).items() if k != b"kTRC"}),
            directory(profile, {**tags(profile), b"D2B0": bytes(12)}),
        ]:
            check(evaluate(c, "gray-policy", alt) == "0")
        for i in range(4):
            forward, reverse = gray_words(c, profile, i)
            check(forward <= 1 and reverse <= 1, c, i, forward, reverse)
            for b in (8, 10):
                err = gray_file(c, profile, i, b)
                check(err <= 1, c, b, i, err)
                yield [c, b, i, len(codes), f"{forward:.6f}", int(reverse), 4096, int(err)]


if __name__ == "__main__":
    save(
        "gray",
        "codec depth intent words forward_max16 reverse_max16 image_pixels image_max16",
        exercise(),
    )
