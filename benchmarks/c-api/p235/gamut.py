# SPDX-License-Identifier: LGPL-3.0-or-later
"""DCI-P3 cinema white is distinct from Display P3. Validate both encoders, both readers,
and linear-light output before and after clipping. No display brightness is inferred."""

from common import CODECS, LIBS, WORK, OK, fnv, run, one, check, save
from profiles import coded_color, signal_layer, dci, p3, label
from boxes import Directory, atom
from signals import trace
import lcms
import numpy as np

white = {1: (0.3127, 0.3290), 9: (0.3127, 0.3290), 11: (0.314, 0.351), 12: (0.3127, 0.3290)}
primaries = {
    1: [(0.64, 0.33), (0.3, 0.6), (0.15, 0.06)],
    9: [(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)],
    11: [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)],
}
primaries[12] = primaries[11]


def xyz(x, y):
    return np.array([x / y, 1.0, (1 - x - y) / y])


def rgb(p):
    m = np.array([xyz(x, y) for x, y in primaries[p]]).T
    return m @ np.diag(np.linalg.solve(m, xyz(*white[p])))


def bradford(src, dst):
    b = np.array([[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]])
    return np.linalg.solve(b, np.diag((b @ dst) / (b @ src)) @ b)


def gamut(src, dst):
    return np.linalg.solve(rgb(dst), bradford(xyz(*white[src]), xyz(*white[dst])) @ rgb(src))


def marked(c, profile, cp=11):
    d = Directory(c)
    # The ICC uses an unscaled gamma of 2.6, not the ST 428 reference luminance.
    signal_layer(d, 1, dci, (cp, 2, 6, 1))
    d.items[1][2].append((atom(b"colr", b"prof", profile), False))
    return d.encode()


def matrix(codec, profile, target):
    gray = np.repeat(np.linspace(0, 65535, 1024).round()[:, None], 3, axis=1)
    rgb = np.vstack(
        (gray, np.eye(3) * 65535, np.random.default_rng(235).integers(65536, size=(4096, 3)))
    ).astype("<u2")
    rgb.tofile(WORK / "codes.rgb")
    run("./gamut", codec, "matrix")
    values = np.fromfile(WORK / "gamut.f64", "<f8").reshape(-1, 3)
    # Solve from primary xy values, including adaptation and out-of-gamut samples.
    vectors = np.vstack((np.eye(3), np.ones(3), [-0.4, 0.75, 1.6]))
    pairs = (11, 12, 1, 9)
    ref = np.vstack([vectors @ gamut(src, dst).T for src in pairs for dst in pairs])
    signed = values[: len(ref)]
    check(np.max(np.abs(signed - ref)) < 5e-10 and signed.min() < 0 and signed.max() > 1)
    actual = values[len(ref) :].reshape(-1, 3, 3)
    x = rgb / 65535.0
    linear = np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4)
    for k, data in enumerate((x, linear, x**2.6 * (52.37 / 48))):
        check(np.max(np.abs(actual[:, k] - data @ gamut(11, 9).T)) < 1e-10)
    # Little CMS reads the quantized matrix/TRC tags, including the exact
    # ICC gamma. Compare in float *before* clipping and restore ST 428 scale.
    expected = lcms.transform(profile, target, x, floating=True).astype(float) * (52.37 / 48)
    delta = np.abs(actual[:, 2] - expected) * 65535
    check(delta.max() < 4 and np.max(np.ptp(actual[:1024, 2], axis=1)) < 1e-9, delta.max())
    return len(ref), len(x), f"{delta.max():.4f}"


def assess(codec, side, vui, profile, target):
    f = coded_color(codec, vui, False, side)
    _, fields = trace(f, codec, color=True)
    check(
        len(fields) >= 3
        and len(fields) % 3 == 0
        and all(int(s.split()[-1]) == vui[i % 3] for i, s in enumerate(fields)),
        fields,
    )
    run("./gamut", codec, "file", f, vui[0])
    decoded = []
    for reader in LIBS:
        signal = one(reader, "signal", "read", f, 99, 99, 1)
        check(signal[1:4] == [label(vui), OK, label(vui)], codec, side, reader, signal)
        result = one(reader, "probe", f, "serial", 0, 1, 0, 1, 14, "read.rgb")
        buf = (WORK / "read.rgb").read_bytes()
        check(result[5] == OK and len(buf) == 64 * 64 * 6)
        decoded.append(buf)
    check(decoded[0] == decoded[1])
    codes = np.frombuffer(decoded[0], "<u2").reshape(-1, 3) / 1023.0
    row = [codec, side, *vui, fnv(decoded[0])]
    if vui == p3:
        return [*row, "", ""]
    reference = np.clip((codes**2.6 * (52.37 / 48)) @ gamut(11, 9).T, 0.0, 1.0)
    for t in (1, 4):
        for s in (0, 1):
            hdr = np.fromfile(WORK / f"hdr-{t}-{s}.rgb", "<u2").reshape(-1, 3)
            check(np.array_equal(hdr, np.rint(reference * 65535)), codec, side, s, t)
    icc = "tag." + codec
    (WORK / icc).write_bytes(marked(codec, profile))
    run("./gamut", codec, "icc", icc, 11)
    ref = lcms.transform(profile, target, codes, floating=True)
    measured = np.fromfile(WORK / "icc.rgb", "<u2").reshape(-1, 3)
    maximum = int(np.max(np.abs(measured - np.rint(np.clip(ref, 0.0, 1.0) * 65535))))
    check(maximum <= 2, maximum)
    (WORK / icc).write_bytes(marked(codec, profile, cp=12))
    run("./gamut", codec, "conflict", icc, 11)
    return [*row, 0, maximum]


def main():
    profile = lcms.profile(white[11], primaries[11], 2.6)
    target = lcms.profile(white[9], primaries[9], 1)
    rows = []
    for codec in CODECS:
        results = matrix(codec, profile, target)
        for side in LIBS:
            for vui in (dci, p3):
                rows.append([*assess(codec, side, vui, profile, target), *results])
    save(
        "gamut",
        "codec writer primaries transfer matrix full rgb10 st428_max16 icc_max16 signed_vectors lcms_samples lcms_max_unclipped16",
        rows,
    )


if __name__ == "__main__":
    main()
