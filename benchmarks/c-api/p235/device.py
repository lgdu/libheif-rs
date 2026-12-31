# SPDX-License-Identifier: LGPL-3.0-or-later
"""ICC floating-point display transforms, explicit RGB links and measured neutral patches."""

from itertools import product
from pathlib import Path
import os
from struct import pack
import numpy as np

from common import CODECS, LIBS, OK, WORK, check, one, run, save
from gamut import marked, primaries, white
from profile_data import display, matrix, tags
from p218_devices import chart_error
from p218_profiles import inputs
import lcms


def mstage(m, offset=(0, 0, 0)):
    return b"matf" + pack(">IHH", 0, 3, 3) + np.r_[m.ravel(), offset].astype(">f4").tobytes()


def cstage(dims):
    data = np.array(np.meshgrid(*(np.linspace(0, 1, i) for i in dims), indexing="ij")).transpose(
        1, 2, 3, 0
    )
    return (
        b"clut"
        + pack(">IHH", 0, 3, 3)
        + bytes([*dims])
        + bytes(13)
        + (data * 0.75 + 0.125).astype(">f4").tobytes()
    )


def mpet(*stages):
    base = 16 + 8 * len(stages)
    offsets = b""
    for s in stages:
        offsets += pack(">II", base, len(s))
        base += len(s)
    return b"mpet" + pack(">IHHI", 0, 3, 3, len(stages)) + offsets + b"".join(stages)


def as_link(data):
    b = bytearray(data)
    b[12:24] = b"linkRGB RGB "
    return bytes(b)


def curve(*stages, breaks=()):
    return (
        b"curf"
        + pack(">IHH", 0, len(stages), 0)
        + np.asarray(breaks, dtype=">f4").tobytes()
        + b"".join(stages)
    )


def parf(gamma=1.0, a=1.0, b=0.0, c=0.0):
    return b"parf" + pack(">IHH4f", 0, 0, 0, gamma, a, b, c)


def sample(values):
    return b"samf" + pack(">II", 0, len(values)) + np.asarray(values, dtype=">f4").tobytes()


def cvst(*curves):
    offsets = b""
    payload = b""
    for stage in curves:
        offsets += pack(">II", 36 + len(payload), len(stage))
        payload += stage
    return b"cvst" + pack(">IHH", 0, 3, 3) + offsets + payload


gray = np.repeat(np.arange(0, 65536, 257)[:, None], 3, axis=1)
codes = np.vstack(
    (gray, np.eye(3) * 65535, np.random.default_rng(235).integers(65536, size=(4096, 3)))
).astype("<u2")


def evaluate(c, op, p, x=codes, t=0):
    x.tofile(WORK / "colors.rgb")
    (WORK / "device.icc").write_bytes(p)
    res = run("./device", c, op, "device.icc", t)
    if op in ("policy", "gray-policy"):
        return res[0]
    return np.fromfile(
        WORK / ("colors.f64" if op == "source" else "colors.out"), "<f8" if op == "source" else "<u2"
    ).reshape(-1, 3)


stage = cvst(
    curve(parf(2)),
    curve(parf(0.5)),
    curve(parf(1), sample([0.2, 0.4, 0.6, 1.0]), parf(1), breaks=[0.0, 1.0]),
)


def embedded(c, p, t):
    f = marked(c, p, cp=2)
    name = "device." + c
    (WORK / name).write_bytes(f)
    raw = []
    for side in LIBS:
        r = one(side, "probe", name, "serial", 0, 0, 0, 1, 14, "codes.bin")
        check(r[5] == OK, r)
        raw.append((WORK / "codes.bin").read_bytes())
    check(raw[0] == raw[1] and len(raw[0]) == 64 * 64 * 6)
    x = np.frombuffer(raw[0], "<u2").reshape(-1, 3)
    y = evaluate(c, "embedded", f, t=t)
    source = evaluate(c, "source", p, np.rint(x.astype(float) * 65535.0 / 1023.0).astype("<u2"), t)
    return abs(y - np.rint(np.clip(source, 0, 1) * 65535.0)).max()


def system_link(version):
    source = lcms.profile(white[12], primaries[12], 2)
    target = lcms.profile(white[9], primaries[9], 2.25)
    link = lcms.use("Transform2DeviceLink", lcms.Ptr, lcms.Ptr, lcms.Float, lcms.U32)
    a = lcms.open_profile(source, len(source))
    b = lcms.open_profile(target, len(target))
    op = lcms.new_transform(a, lcms.RGB_16, b, lcms.RGB_16, 1, 0x0140)
    try:
        profile = link(op, version, 2)
        try:
            return lcms.as_bytes(profile)
        finally:
            if profile:
                lcms.close(profile)
    finally:
        lcms.delete(op)
        lcms.close(a)
        lcms.close(b)


def identity8():
    ramp = bytes(range(256)) * 3
    clut = bytes(v for pixel in product([0, 255], repeat=3) for v in pixel)
    m = b"mft1" + pack(">I4B", 0, 3, 3, 2, 0) + (np.eye(3) * 65536).astype(">i4").tobytes()
    p = as_link(display({b"A2B0": m + ramp + clut + ramp}))
    return p[:8] + b"\x02\x40" + p[10:]


def measured(p):
    t = tags(p)[b"targ"].replace(b"\r", b"")
    rows = t.split(b"BEGIN_DATA\n", 1)[1].split(b"END_DATA", 1)[0].splitlines()
    patches = np.array([line.split()[:7] for line in rows if line.strip()], float)
    axis = patches[np.ptp(patches[:, 1:4], axis=1) == 0]
    x = np.rint(axis[:, 1:4] / axis[0, 1] * 65535.0).astype("<u2")
    return x, axis[:, 4:7] / axis[0, 5]


def source_ref(p, x, intent):
    pcs = lcms.transform(p, lcms.xyz_profile(), x / 65535.0, intent, True, dst_fmt=lcms.XYZ_FLT)
    return pcs @ np.linalg.inv(matrix(9)).T


def log_exp():
    return cvst(
        curve(parf(), b"parf" + pack(">IHH5f", 0, 1, 0, 1.5, 0.5, 99.0, 1.0, 0.0), breaks=[0.0]),
        curve(b"parf" + pack(">IHH5f", 0, 2, 0, 1.0, 2.0, 1.0, 0.0, -1.0)),
        curve(parf(), b"parf" + pack(">IHH5f", 0, 1, 0, 1.0, 1.0, 9.0, 1.0, 0.0), breaks=[0.0]),
    )


def profiles():
    for i in range(4):
        p = display(
            {
                f"D2B{i}".encode(): mpet(stage, cstage((3, 4, 5)), mstage(matrix(11))),
                f"B2D{i}".encode(): mpet(mstage(np.linalg.inv(matrix(11))), cstage((5, 4, 3)), stage),
            }
        )
        # Always go through XYZ, without asking Little CMS to gamut-map to BT.2020.
        xyz = codes / 65535.0 @ matrix(9).T
        ref_src = source_ref(p, codes, i)
        ref_dst = lcms.transform(lcms.xyz_profile(), p, xyz, i, True, src_fmt=lcms.XYZ_FLT)
        for c in CODECS:
            a = evaluate(c, "source", p, t=i)
            b = evaluate(c, "target", p, t=i)
            src = np.max(abs(a - ref_src) * 65535.0)
            dst = np.max(abs(b - np.rint(ref_dst.astype(float) * 65535.0)))
            img = embedded(c, p, i)
            check(src < 0.04 and dst <= 1 and img == 0, c, i, src, dst, img)
            yield [c, i, len(codes), f"{src:.6f}", int(dst), 4096, int(img)]


def links():
    named = {
        "mft1": identity8(),
        "mft2": system_link(2.4),
        "mAB": system_link(4.3),
        "mpet": as_link(display({b"D2B0": mpet(stage, cstage((3, 4, 5)), mstage(np.eye(3)))})),
        "mpet-log-exp": as_link(display({b"D2B0": mpet(log_exp())})),
    }
    for label, p in named.items():
        check(
            tags(p)[b"D2B0" if label.startswith("mpet") else b"A2B0"][:4].strip() == label[:4].encode()
        )
        ref = lcms.transform(p, None, codes)
        for c in CODECS:
            y = evaluate(c, "link", p)
            diff = np.abs(y.astype(int) - ref)
            check(diff.max() <= 1, c, label, diff.max())
            yield [c, label, len(codes), diff.max(), np.count_nonzero(diff)]


def controls():
    ident = mstage(np.eye(3))
    forward = display({b"D2B0": mpet(ident)})
    backwards = display({b"B2D0": mpet(ident)})
    link = as_link(forward)
    # Two elements can share a single record. Both have to be applied.
    shared = mpet(mstage(np.eye(3) * 0.5), ident)
    shared = shared[:24] + shared[16:24] + shared[32 : 32 + len(ident)]
    yield "source", forward, 0, "1,0,0"
    yield "target", backwards, 0, "0,1,0"
    yield "source-intent", forward, 1, "0,0,0"
    yield "target-intent", backwards, 2, "0,0,0"
    yield "link", link, 0, "0,0,1"
    yield "link-cmyk", link[:20] + b"CMYK" + link[24:], 0, "0,0,0"
    yield "link-inverse", as_link(backwards), 0, "0,0,0"
    yield "link-v42", link[:9] + bytes([0x20]) + link[10:], 0, "0,0,0"
    yield "alias", as_link(display({b"D2B0": shared})), 0, "0,0,1"
    yield "unsupported-element", display({b"D2B0": mpet(b"bACS" + ident[4:])}), 0, "0,0,0"
    yield (
        "unsupported-channels",
        display({b"D2B0": mpet(ident[:9] + bytes([4]) + ident[10:])}),
        0,
        "0,0,0",
    )
    yield "too-many", display({b"D2B0": mpet(*[ident] * 65)}), 0, "0,0,0"


def policy():
    for label, p, i, expected in controls():
        for c in CODECS:
            result = evaluate(c, "policy", p, t=i)
            check(result == expected, c, label, result)
            if label == "alias":
                check(np.array_equal(evaluate(c, "link", p), np.floor(codes / 4.0 + 0.5)))
            yield [c, label, i, *result.split(",")]


def patches():
    # These are measurements recorded in the pinned profile's CGATS tag.
    # Keep device fit separate from software reproduction error.
    for name, _, path in inputs(Path(os.environ["P218_PROFILES"]), True):
        if name in ("D1", "D5-patches"):
            continue
        p = path.read_bytes()
        x, m = measured(p)
        ref = source_ref(p, x, 1)
        for c in CODECS:
            y = evaluate(c, "source", p, x, 1)
            err = np.max(abs(ref - y) * 65535.0)
            delta = chart_error(m, y)
            check(err < 3.0 and np.isfinite(delta).all(), name, err)
            yield [c, name, len(x), f"{err:.6f}", f"{delta.mean():.6f}", f"{delta.max():.6f}"]


if __name__ == "__main__":
    save("display", "codec intent colors source_max16 target_max16 image_pixels image_max16", profiles())
    save("links", "codec format colors max16 unequal_words", links())
    save("intent", "codec case intent source target link", policy())
    save("neutral", "codec profile patches lcms_max16 mean_de76 max_de76", patches())
