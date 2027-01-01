# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare the full color path, intermediate planes, odd tail and precision order separately."""

from array import array
import csv
from pathlib import Path
import platform
import subprocess
import sys


# Both the exhaustive colour jobs and the conditional Cargo replay consume
# the compare_order fixtures. Each case here writes a distinct set of inputs.
REFERENCE_CASES = ("P23 rounding order", "P24 RGB expansion", "P25 FMA ordering")


def require(value, *details):
    if not value:
        raise ValueError(details)


def load(prefix, suffix, bits):
    data = Path(str(prefix) + suffix).read_bytes()
    require(sys.byteorder == "little", sys.byteorder)
    return list(array("B" if bits == 8 else "H", data))


def expansion(x, depth):
    return x if depth == 8 else (x << (depth - 8)) | (x >> (16 - depth))


def matrix(rgb, bits, n):
    # BT.709 in double precision. The conversion library can differ by one
    # unit at a half-integer boundary due to single-precision coefficients.
    limit = 1 << bits
    data = [[], [], []]
    for r, g, b in zip(rgb[:n], rgb[n : 2 * n], rgb[2 * n :], strict=True):
        y = r * 0.2126 + g * 0.7152 + b * 0.0722
        for plane, t in zip(
            data, (y, (b - y) / 1.8556 + limit / 2, (r - y) / 1.5748 + limit / 2), strict=True
        ):
            plane.append(min(limit - 1, max(0, int(t + 0.5))))
    return sum(data, [])


def subsample(values, w, h):
    result = list(values[: w * h])
    for c in (1, 2):
        for y in range(h):
            for x in range(0, w, 2):
                i = (c * h + y) * w + x
                result.append((values[i] + values[i + int(x + 1 < w)] + 1) // 2)
    return result


def delta(a, b):
    d = [abs(x - y) for x, y in zip(a, b, strict=True)]
    return sum(x != 0 for x in d), max(d)


def verify(work, native, sharp):
    arm = native and platform.machine() == "aarch64"
    rows = []
    for w, h in ((1, 9), (13, 9), (35, 17), (31, 1)):
        n = w * h
        for mode in (0, 1, 2):
            for bits in (8, 10, 12):
                key = work / f"{w}-{bits}-{mode}"
                a, b = [load(key, "-444" + suffix, bits) for suffix in ("", ".rsraw")]
                require(len(a) == 3 * n, key)
                count, maximum = delta(a, b)
                if mode == 2:
                    for suffix, output in (("", a), (".rsraw", b)):
                        narrow = load(work / f"{w}-8-2", "-444" + suffix, 8)
                        require(output == [expansion(x, bits) for x in narrow], key, suffix, "expand")
                    require(
                        maximum <= {8: 1, 10: 5, 12: 17}[bits] and (arm or not count),
                        key,
                        count,
                        maximum,
                    )
                    if w == 13:
                        require(
                            b[99] == expansion(112, bits)
                            and a[99] == expansion(111 if arm else 112, bits),
                            key,
                            a[99],
                            b[99],
                        )
                    rows.append(
                        (
                            w,
                            h,
                            mode,
                            bits,
                            "matrix-then-expand",
                            len(a),
                            0,
                            count,
                            maximum,
                            0,
                            0,
                            0,
                            0,
                            0,
                            a[99] if w == 13 else "",
                            b[99] if w == 13 else "",
                        )
                    )
                    continue
                rgb = load(key, "-input", bits)
                model = matrix(rgb, bits, n)
                cmp_count, cmp_max = delta(b, model)
                require(cmp_max <= 1 and maximum <= int(arm), key, count, maximum, cmp_max)
                rows.append(
                    (
                        w,
                        h,
                        mode,
                        bits,
                        "444",
                        len(a),
                        0,
                        count,
                        maximum,
                        cmp_count,
                        cmp_max,
                        0,
                        0,
                        0,
                        "",
                        "",
                    )
                )
                expected = subsample(b, w, h)
                pitch = (w + 1) // 2
                tail = [n + (c * h + y + 1) * pitch - 1 for c in range(2) for y in range(h)]
                for route in ("direct", "staged"):
                    plan = Path(f"{key}-{route}.plan").read_text()
                    missing = (
                        {tail[h - 1], tail[-1]} if "Op_YCbCr444_to_YCbCr422_average" in plan else set()
                    )
                    ref = load(key, "-" + route, bits)
                    rs = load(key, "-" + route + ".rsraw", bits)
                    require(len(rs) == len(ref) == len(expected), key, route)
                    changes = [
                        abs(x - y)
                        for i, (x, y) in enumerate(zip(ref, rs, strict=True))
                        if i not in missing
                    ]
                    diff, err = delta(rs, expected)
                    taildiff, tailmax = delta([rs[i] for i in tail], [expected[i] for i in tail])
                    require(
                        max(changes) <= int(arm) and (route != "staged" or not diff),
                        key,
                        route,
                        max(changes),
                        diff,
                        err,
                    )
                    rows.append(
                        (
                            w,
                            h,
                            mode,
                            bits,
                            route,
                            len(changes),
                            len(missing),
                            sum(d > 0 for d in changes),
                            max(changes),
                            diff,
                            err,
                            len(tail),
                            taildiff,
                            tailmax,
                            "",
                            "",
                        )
                    )
    require(len(rows) == 84, len(rows))
    with (work / "p235-rounding.csv").open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(
            "width height pattern bits route checked unwritten different max_abs model_different model_max tail tail_different tail_max libheif_y99 rust_y99 native sharp".split()
        )
        writer.writerows((*row, int(native), int(sharp)) for row in rows)


def compare(root, exe, env, rust, work, native, sharp):
    from p24.precision import verify as verify_precision
    from p25.precision import verify as verify_exact

    for title in REFERENCE_CASES:
        subprocess.run(
            [exe, title, "--rng-seed", "135", "-r", "compact"], cwd=work, env=env, check=True
        )
    subprocess.run(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "heif-pixels",
            "--test",
            "color_state",
            "--",
            "--ignored",
            "--exact",
            "rounding::compare_order",
        ],
        cwd=root,
        env=dict(rust, P201_DIR=str(work)),
        check=True,
    )
    verify(work, native, sharp)
    verify_precision(work, native, sharp)
    verify_exact(work, native, sharp)
