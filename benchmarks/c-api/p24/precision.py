# SPDX-License-Identifier: LGPL-3.0-or-later
"""Separate upstream-vs-Rust rounding from the operation on each side's actual input."""
import csv
from pathlib import Path
import platform
from struct import unpack

from p235.rounding import delta, expansion, load, matrix, require, subsample


def rgb(work):
    for bits in (10, 12):
        for alpha in (0, 1):
            n, count = 256 * 3, 3 + alpha
            for chroma, mode in [(3, "planar"), (12 + alpha, "be"), (14 + alpha, "le")]:
                def channel(path, i):
                    raw = (work / path).read_bytes()
                    samples = unpack((">" if mode == "be" else "<") + str(n * count) + "H", raw)
                    if chroma == 3:
                        return list(samples[n * i:n * (i + 1)])
                    return list(samples[i::count])

                prefix = f"rgb-{bits}-{alpha}-{chroma}"
                for i in range(count):
                    expected = [expansion((x + y * 73 + i * 41) % 256, bits)
                                for y in range(3) for x in range(256)]
                    ref, rust = [channel(prefix + ext, i) for ext in ("", ".rsraw")]
                    require(ref == rust == expected, prefix, i, delta(ref, expected), delta(rust, expected))
                    yield [256, 3, alpha, bits, "rgb-" + mode, "RGBA"[i], n, 0, 0, 0, 0, 0, 0, 0]


def measurements(work):
    # For the matrix the model uses double precision. For a later operation
    # compare against a separate integer model applied to each actual 4:4:4
    # intermediate. A propagated 1 LSB discrepancy is not a second error.
    for w, h in ((1, 9), (13, 9), (35, 17), (31, 1)):
        n = w * h
        for mode in (0, 1, 2):
            for bits in (8, 10, 12):
                key = work / f"{w}-{bits}-{mode}"
                routes = ["expand"] if mode == 2 else ["444", "direct", "staged"]
                for route in routes:
                    half = route in ("direct", "staged")
                    suffix = "-" + route if half else "-444"
                    plan = Path(str(key) + suffix + ".plan").read_text()
                    incomplete = half and "Op_YCbCr444_to_YCbCr422_average" in plan
                    results, models = [], []
                    for ext in ("", ".rsraw"):
                        results.append(load(key, suffix + ext, bits))
                        if half:
                            model = subsample(load(key, "-444" + ext, bits), w, h)
                        elif mode == 2:
                            narrow = load(work / f"{w}-8-2", "-444" + ext, 8)
                            model = [expansion(v, bits) for v in narrow]
                        else:
                            model = matrix(load(key, "-input", bits), bits, n)
                        models.append(model)
                    offset = 0
                    for c in ("Y", "Cb", "Cr"):
                        count = (w + 1) // 2 * h if half and c != "Y" else n
                        missing = int(incomplete and c != "Y")
                        end = offset + count - missing
                        ref, rust, ma, mb = [v[offset:end] for v in results + models]
                        a, am = delta(ref, ma)
                        b, bm = delta(rust, mb)
                        different, maximum = delta(ref, rust)
                        require(max(am, bm) <= int(route == "444"), key, route, c, a, b, am, bm)
                        yield [w, h, mode, bits, route, c, len(ref), missing,
                               different, maximum, a, am, b, bm]
                        offset += count
                    require(all(len(v) == offset for v in results + models), key, route)


def verify(work, native, sharp):
    rows = list(measurements(work)) + list(rgb(work))
    require(len(rows) == 294, len(rows))
    arch = platform.machine()
    if not (native and arch == "aarch64"):
        require(all(row[8] == 0 for row in rows), "unexpected precision drift")
    with (work / "p24-precision.csv").open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(("arch native sharp width height pattern bits route plane checked unwritten "
                         "different max_delta original_model original_max rust_model rust_max").split())
        writer.writerows((arch, int(native), int(sharp), *row) for row in rows)
    print("P24 precision", len(rows), "planes", sum(r[6] for r in rows), "values")
