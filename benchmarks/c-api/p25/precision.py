# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep matrix, subsampling and depth errors separate, with a rational BT.709 control."""
import csv
from ctypes import CDLL, c_float
from ctypes.util import find_library
from fractions import Fraction as F
from itertools import product
import platform

from p235.rounding import delta, expansion, load, require, subsample


def rational(input_codes, w, h, bits):
    n = w * h
    # Dot products use exact decimal weights. Normalize the differences
    # using H.273, never the rounded output of an intermediate operator.
    rgb = zip(input_codes[:n], input_codes[n:2*n], input_codes[2*n:], strict=True)
    kr, kb = F("0.2126"), F("0.0722")
    mid = 1 << (bits - 1)
    values = []
    for r, g, b in rgb:
        y = kr * r + (1 - kr - kb) * g + kb * b
        values.append((y, mid + (b - y) / (2 - 2 * kb), mid + (r - y) / (2 - 2 * kr)))

    def code(v):
        return min(2 * mid - 1, max(0, int(v + F(1, 2))))

    def channel(c, step):
        for j in range(0, n, w):
            for x in range(0, w, step):
                group = values[j+x:j+min(w, x+step)]
                yield code(sum(v[c] for v in group) / len(group))

    return {tag: [v for c in range(3) for v in channel(c, step if c else 1)]
            for tag, step in [("444", 1), ("422", 2)]}


def f32(x):
    return c_float(x).value


# The native Linux builds have libm. fmaf evaluates the product and addition
# at one rounding, even when the runner lacks a hardware FMA instruction.
fma = CDLL(find_library("m")).fmaf
fma.argtypes = [c_float, c_float, c_float]
fma.restype = c_float


def models(samples, bits, matrix):
    # Match nclx.cc's f32 coefficients, vary only contraction. GCC can
    # contract either input product in the first sum and/or the blue term.
    r, b = map(f32, (0.2126, 0.0722) if matrix == 1 else (0.299, 0.114))
    g = f32(f32(1 - r) - b)
    weights = [(r, g, b), (f32(-r/f32(1-b)/2), f32(-g/f32(1-b)/2), 0.5),
               (0.5, f32(-g/f32(1-r)/2), f32(-b/f32(1-r)/2))]
    n = len(samples) // 3
    values = []
    for i, (u, v, w) in enumerate(weights):
        for x, y, z in zip(samples[:n], samples[n:2*n], samples[2*n:], strict=True):
            a, t, c = f32(x*u), f32(y*v), f32(z*w)
            mid = (1 << (bits - 1)) if i else 0

            def code(value):
                return min((1 << bits)-1, max(0, int(f32(f32(mid + value) + 0.5))))

            pair = (f32(a+t), fma(x, u, t), fma(y, v, a))
            values.append(tuple(code(s) for p in pair for s in (f32(p+c), fma(z, w, p))))
    return list(zip(*values, strict=True))


def measures(work, w, h, bits, mode):
    key = work / f"{w}-{bits}-{mode}"
    rgb = load(key, "-input", bits)
    exact = rational(rgb, w, h, bits)
    candidates = models(rgb, bits, 1)
    for tag, suffix in [("444", "-444"), ("422", "-direct")]:
        half = tag == "422"
        orig = load(key, suffix, bits)
        compat = load(key, suffix + ".rsraw", bits)
        high = load(key, f"-{tag}.exact", bits)
        require(high == exact[tag], key, tag, "rational conversion")
        require(compat == (subsample(candidates[0], w, h) if half else list(candidates[0])),
                key, tag, "separate f32")
        if half:
            # Each library must agree with the integer operation on ITS
            # OWN intermediate, including all written odd-column samples.
            ref_model = subsample(load(key, "-444", bits), w, h)
            plan = (work / f"{key.name}-direct.plan").read_text()
            incomplete = "Op_YCbCr444_to_YCbCr422_average" in plan
        offset = 0
        for channel in ("Y", "Cb", "Cr"):
            size = ((w+1)//2 if half and channel != "Y" else w) * h
            missing = int(half and incomplete and channel != "Y")
            group = slice(offset, offset + size - missing)
            ref, rs, precise = orig[group], compat[group], high[group]
            failed = 0
            if half:
                require(ref_model[group] == ref, key, tag, channel)
            else:
                failed = sum(v not in options for v, options in
                             zip(ref, zip(*(m[group] for m in candidates), strict=True), strict=True))
            all_codes = slice(offset, offset + size)
            yield [w, h, mode, bits, tag, channel, size, missing, *delta(ref, rs),
                   *delta(ref, precise), *delta(compat[all_codes], high[all_codes]),
                   *delta(high[all_codes], exact[tag][all_codes]), failed]
            offset += size
        require(offset == len(orig) == len(compat) == len(high), key)


def transition(work, w, h):
    # The default matrix-7 4:2:0 to matrix-6 4:4:4 path used by F063.
    # Establish the first divergence before attributing expansion deltas.
    key = work / f"{w}-8-2"
    for tag in ("up", "rgb", "back"):
        a, b = [load(key, "-" + tag + ext, 8) for ext in ("", ".rsraw")]
        require(len(a) == len(b) == 3*w*h, key)
        if tag == "up":
            require(a == b, key, "bilinear")
        if tag == "back":
            for ext, base in zip(("", ".rsraw"), [a, b], strict=True):
                require(load(key, "-444"+ext, 8) == base, key, "pipeline split")
                for bits in [10, 12]:
                    wide = load(work / f"{w}-{bits}-2", "-444"+ext, bits)
                    require(wide == [expansion(v, bits) for v in base], key, bits, "expansion")
        for i, channel in enumerate(("R", "G", "B") if tag == "rgb" else ("Y", "Cb", "Cr")):
            group = slice(i*w*h, (i+1)*w*h)
            yield [w, h, 2, 8, tag, channel, w*h, 0, *delta(a[group], b[group]), *[""] * 7]


def verify(work, native, sharp):
    rows = []
    for w, h in [(1, 9), (13, 9), (35, 17), (31, 1)]:
        for bits, mode in product((8, 10, 12), (0, 1)):
            rows.extend(measures(work, w, h, bits, mode))
        rows.extend(transition(work, w, h))
    arch = platform.machine()
    require(len(rows) == 180, len(rows))
    require(not any(row[-1] for row in rows), "matrix delta outside f32 operation models")
    if not (arch == "aarch64" and native):
        require(not any(row[8] for row in rows), "unexpected precision difference")
    with (work / "p25-precision.csv").open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(("arch native sharp width height pattern bits route plane samples unwritten "
                         "compat_delta compat_max exact_delta exact_max compat_exact_delta compat_exact_max "
                         "rational_delta rational_max outside_float_models").split())
        writer.writerows((arch, int(native), int(sharp), *r) for r in rows)
    print("P25 precision", len(rows), "planes", sum(r[6] for r in rows), "values")
