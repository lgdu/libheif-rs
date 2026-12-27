#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Pair each application request with its pre-fix and post-fix results."""
import argparse
from collections import Counter
import csv
from pathlib import Path

from compare import require


def read(path):
    rows = {}
    with path.open() as f:
        for r in csv.DictReader(f):
            key = tuple(r[k] for k in ("app", "set", "source", "path"))
            require(key not in rows, key)
            a, b = r["original_sha256"], r["rust_sha256"]
            for side, digest in zip(("original", "rust"), (a, b)):
                n = int(r[side + "_bytes"])
                require((not digest and n == 0) or (n > 0 and len(bytes.fromhex(digest)) == 32), key)
            if a == b:
                require(r["original_bytes"] == r["rust_bytes"], key)
                result = "same" if a else "rejected"
            else:
                result = "different" if a and b else "original-only" if a else "rust-only"
            require(result == r["result"], key)
            rows[key] = r
    require(Counter((k[0], k[1]) for k in rows) ==
            {(app, fmt): n for app in ("magick", "vips") for fmt, n in (("AVIF", 251), ("HEIC", 106))},
            "application coverage")
    return rows


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("before", "after", "output"):
        cli.add_argument(key, type=Path)
    args = cli.parse_args()
    old, new = map(read, (args.before, args.after))
    require(old.keys() == new.keys(), "application inputs changed")
    rows = []
    for key, a in old.items():
        b = new[key]
        require(a["original_sha256"] == b["original_sha256"], key)
        if a["result"] == "original-only":
            require(b["result"] == "same", key)
        else:
            require(a == b, key)
        rows.append([*key, a["result"], b["result"], b["original_bytes"], b["rust_bytes"],
                     b["original_sha256"], b["rust_sha256"]])
    with args.output.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow("app set source path before after original_bytes rust_bytes original_sha256 rust_sha256".split())
        writer.writerows(rows)
    print(Counter((r[0], r[1], r[4], r[5]) for r in rows))


if __name__ == "__main__":
    main()
