#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Validate native primary and auxiliary planes independently on the same encoded data."""
from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
from hashlib import sha256
import sys
from common import LIBS, OK, WORK, check, one, run
from panels import save


@lru_cache(None)
def expected(fmt, salt):
    n = {"400": 4096, "420": 6144, "422": 8192, "444": 12288}[fmt[1:4]]
    bits = int(fmt.partition("p")[2] or 8)
    return b"".join(
        (0 if i % 257 == 0 else (1 << bits) - 1 if i % 257 == 1 else
         (i * 817 + i // 64 * 79 + salt * 37) % (1 << bits)).to_bytes((bits + 7) // 8, "little")
        for i in range(n)
    )


def compare(line):
    backend, mask, fmt, alpha, switch, image_id, aux, status = line.split(",")
    key = (backend, mask, fmt, alpha, switch)
    stem = "ll-" + "-".join(key)
    if status == "rejected":
        check(not image_id and not aux, line)
        return (*key, status, "", "", "", "", "")
    check(status == "accepted" and image_id != aux, line)
    native = (WORK / (stem + ".raw")).read_bytes()
    color, coverage = expected(fmt, 1), expected(alpha, 2)
    check(len(native) == len(color) + len(coverage), key)
    a, b = native[:len(color)], native[len(color):]
    check((a == color) == bool(int(switch) & 1) and (b == coverage) == bool(int(switch) & 2), key)
    out = WORK / (stem + ".from-c")
    for id_, raw in [(image_id, native), (aux, b)]:
        rows = []
        for side in LIBS:
            out.unlink(missing_ok=True)
            row = one(side, "probe", stem + ".heif", "decode", id_, 0, 0, 99, 99, out)
            check(len(row) == 9 and row[5] == OK and not row[7], key, id_, side, row)
            check(out.read_bytes() == raw, key, id_, side, row)
            rows.append(row)
        check(rows[0] == rows[1], key, id_, rows)
    out.unlink()
    # Pin exact raw bytes for lossless data. Lossy reconstructions must match
    # across readers on each host but need not be portable across encoders.
    digest = lambda data, src: sha256(data).hexdigest() if data == src else "lossy"
    return (*key, status, len(a), len(b), digest(a, color), digest(b, coverage), "exact")


def main():
    optional = sys.argv[1:] == ["--optional"]
    lines = run("./lossless", *sys.argv[1:], timeout=240)
    check(len(lines) == (224 if optional else 288), len(lines))
    with ThreadPoolExecutor(max_workers=3) as executor:
        rows = list(executor.map(compare, lines))
    save("lossless-alt" if optional else "lossless",
         "encoder mask format alpha switches status color_bytes alpha_bytes color alpha_plane c_readers",
         rows)


if __name__ == "__main__":
    main()
