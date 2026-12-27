#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Replay stock ImageMagick and libvips modules against two ELF providers."""
import argparse
import csv
import hashlib
import os
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import tempfile

from compare import cases, require


def pixels(app, image, library):
    env = dict(os.environ, LD_DEBUG="libs", LD_BIND_NOW="1", VIPS_CONCURRENCY="2",
               MAGICK_THREAD_LIMIT="2", OMP_NUM_THREADS="2")
    env.pop("LD_PRELOAD", None)
    env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(library), env.get("LD_LIBRARY_PATH")]))
    command = (["magick", f"{image}[0]", "-print", "%wx%h\\n", "-depth", "8", "rgba:-"]
               if app == "magick" else ["vips", "rawsave", image, "/dev/stdout"])
    with tempfile.TemporaryFile() as out:
        result = subprocess.run(command, env=env, stdout=out, stderr=subprocess.PIPE, timeout=150)
        trace = result.stderr.decode(errors="replace").splitlines()
        loaded = [x.split("calling init: ", 1)[1].strip() for x in trace
                  if "calling init: " in x and x.strip().endswith("/libheif.so.1")]
        require(loaded == [str(library / "libheif.so.1")], (app, image, loaded, trace[-6:]))
        require(result.returncode >= 0, (app, image, result.returncode))
        if result.returncode:
            return "rejected", 0, ""
        out.seek(0, 2)
        length = out.tell()
        require(length > 0, (app, image, "no pixels"))
        out.seek(0)
        if app == "magick":
            size = out.readline(32)
            w, h = map(int, size.strip().split(b"x"))
            require(length - len(size) == w * h * 4, (image, size, length))
            out.seek(0)
        return "ok", length, hashlib.file_digest(out, "sha256").hexdigest()


def compare(app, first, second, case):
    kind, source, name, file, digest = case
    require(hashlib.sha256(file.read_bytes()).hexdigest() == digest, file)
    a = pixels(app, file, first)
    b = pixels(app, file, second)
    if a == b:
        state = "same" if a[0] == "ok" else "rejected"
    elif a[0] != b[0]:
        state = "original-only" if a[0] == "ok" else "rust-only"
    else:
        state = "different"
    return [app, kind, source, name, state, *a[1:], *b[1:]]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for arg in ("original", "rust", "heic", "avif", "output"):
        p.add_argument("--" + arg, required=True, type=Path)
    p.add_argument("--jobs", type=int, default=2)
    p.add_argument("--app", choices=["magick", "vips"], action="append")
    args = p.parse_args()
    first, second = args.original.absolute(), args.rust.absolute()
    require(not (first / "libheif.so.1").samefile(second / "libheif.so.1"), "identical providers")
    with ThreadPoolExecutor(max_workers=args.jobs) as pool, args.output.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow("app set source path result original_bytes original_sha256 rust_bytes rust_sha256".split())
        for app in args.app or ["magick", "vips"]:
            counts = Counter()
            for row in pool.map(lambda case: compare(app, first, second, case), cases(args)):
                writer.writerow(row)
                counts[row[4]] += 1
                out.flush()
            print(app, counts, flush=True)


if __name__ == "__main__":
    main()
