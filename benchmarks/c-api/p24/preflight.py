#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Inspect the original 60 grid outputs and change only fixed-size ftyp words in temporary copies."""
from collections import Counter
from branded import matrix
from common import WORK, check, run
from panels import save


def main():
    rows = []

    def check_brands(case, data, strict, diagnostic):
        end = int.from_bytes(data[:4], "big")
        check(data[4:12] == b"ftypavif" and 20 <= end <= len(data), case)
        files = []
        for label in ("both", "major", "compatible", "neither"):
            copy = bytearray(data)
            if label in ("compatible", "neither"):
                copy[8:12] = b"mif1"
            if label in ("major", "neither"):
                for off in range(16, end, 4):
                    if copy[off:off + 4] == b"avif":
                        copy[off:off + 4] = b"mif1"
            path = WORK / (label + ".avif")
            path.write_bytes(copy)
            files.append(path)
        results = run("./preflight", *files)
        for path, result in zip(files, results, strict=True):
            (actual,) = run("./avif", path)
            if path.stem == "neither":
                check("ftyp" in actual.lower(), case, path, actual)
                expected = "brand"
            else:
                check(actual == diagnostic, case, path, actual, diagnostic)
                expected = strict
            # When an original edge tile is both short and odd, either
            # geometry check must run before any decoder is selected.
            two_errors = (case[0:4] == ("upstream", "incremental", 65, 65)
                          and path.stem != "neither")
            check(result == ("short" if two_errors else expected), case, path, result, expected)
            check((result == "exact") == (expected == "exact"), case, path)
            rows.append((*case, path.stem, result, expected))

    matrix(check_brands)
    check(len(rows) == 240, len(rows))
    print("strict grid", Counter((r[-2], r[-1]) for r in rows))
    save("grid", "writer mode width height bits alpha sub420 brand preflight libavif", rows)


if __name__ == "__main__":
    main()
