#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Pinned extra public inputs and the AVIF arm of the P13 RGB8 benchmark."""
import argparse
from hashlib import sha256
from itertools import permutations
import json
import os
from pathlib import Path
import platform
import re
import subprocess

from perf import BIN, STACK, digest, measure, require

SHARP = "lovell/sharp/c9234b9b5c8a70b272a5468b008a2c86558039c0/test/fixtures/"
PILLOW = "bigcat88/pillow_heif/a0da9ad20e8d962ecaa3594a37be79e48e5e3ed7/"
FOX = "AOMediaCodec/av1-avif/bf4c18d1f3971069b75e87d6ee469790589f4f09/testFiles/Link-U/"
FILES = {
    "extra-3": (PILLOW + "tests/images/heif_other/pug.heic",
                "1ddce96766efbfa0f6bdf634bdab26bdeff831393df8d67f4cdc7b7a7afebc67"),
    "extra-4": (PILLOW + "benchmarks/image_large.heic",
                "381c81913d9f155e33b600c8af1644f1642739b794c4cb164597a7bb04b6dca7"),
    "pitm": (SHARP + "pitm.avif", "65e51cd618da1ca866bca1fdec6b2d52f1340b13dd13d1f20b25f03bab5f4a28"),
    "cosmos": (SHARP + "sdr_cosmos12920_cicp1-13-6_yuv444_full_qp10.avif",
               "f6b6be6163f131dd7e3450db12ef3cb9e48d66acca3b79ef06b79954e8769b43"),
    "fox-10": (FOX + "fox.profile0.10bpc.yuv420.avif",
               "3f64c834081df61854d514fab050998cae2d236952c3f4d8c9fc18d99965c820"),
    "fox-8": (FOX + "fox.profile0.8bpc.yuv420.avif",
              "d0ca9be129d6d06a65f7e852388c9d017b23bf5349af166634a6dacd567dd5e9"),
}


def inputs(root, download, *, avif_only=False):
    for label, (relative, expected) in FILES.items():
        path = root / Path(relative).name
        if avif_only and path.suffix != ".avif":
            continue
        if download:
            subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "3",
                            "https://raw.githubusercontent.com/" + relative, "-o", path], check=True)
        require(digest(path) == expected, label)
        yield label, path


def avif(data, report, *, previous=None):
    native = STACK / "native/lib"
    env = dict(os.environ, LD_LIBRARY_PATH=str(native), LD_BIND_NOW="1")
    workers = {"upstream": BIN / "reference", "rust": BIN / "avif-rgb"}
    if previous is not None:
        workers["previous"] = previous
    order = list(permutations(workers))
    for key, exe in workers.items():
        listing = subprocess.check_output(["ldd", exe], text=True, env=env)
        match = re.search(r"libdav1d\.so\.6 => (.*?) \(", listing)
        require(match and (native / "libdav1d.so.6").samefile(match[1]), "wrong decoder")
        require(("libheif.so" in listing) == (key == "upstream"), "wrong provider")
    require(platform.machine() == report["arch"] and len(report["cpus"]) == 2, "hardware mismatch")
    report["dav1d"] = digest(native / "libdav1d.so.6")
    report["avif_worker"] = digest(workers["rust"])
    if previous is not None:
        report["previous_worker"] = digest(previous)
    for label, path in inputs(data, False, avif_only=True):
        info = subprocess.check_output([workers["upstream"], path, "1", "info"], env=env)
        w, h, bits, alpha, _, grid = map(int, info.split())
        require(not alpha and w * h > 0, "not opaque")
        expected = None
        for n in (1, 2):
            os.sched_setaffinity(0, report["cpus"][:n])
            for key, exe in workers.items():
                mode = "check-avif-rgb8" if key == "upstream" else "rgb8"
                buf = subprocess.check_output([exe, path, str(n), mode], env=env, timeout=90)
                header, rgb = buf.split(b"\n", 1)
                require(header == f"{w} {h} 8".encode() and len(rgb) == w*h*3, "RGB layout")
                current = sha256(rgb).hexdigest()
                require(expected in (None, current), f"{label} RGB mismatch")
                expected = current
            trials = {k: [] for k in workers}
            for i in range(14):
                for key in order[(1 - i) % len(order)]:
                    mode = "time-avif-rgb8" if key == "upstream" else "time-rgb8"
                    value = measure((workers[key], env), path, n, w, h, mode)
                    if i >= 2:
                        trials[key].append(value)
            report["rows"].append(dict(label=label, width=w, height=h, bits=bits, grid=grid,
                                       cpus=n, rgb_sha256=expected, trials_ns_kib=trials))
            print(label, n, "verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("data", type=Path)
    parser.add_argument("--append", type=Path)
    args = parser.parse_args()
    if args.append:
        report = json.loads(args.append.read_text())
        require(len(report["rows"]) == 18, "expected HEIC measurements")
        avif(args.data, report)
        args.append.write_text(json.dumps(report, indent=2) + "\n")
    else:
        list(inputs(args.data, True))
