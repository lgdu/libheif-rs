#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Private Apple photos in, aggregate layer and oriented sample counts out."""

import argparse
import csv
from collections import Counter
from hashlib import sha256
from io import BytesIO
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import xml.etree.ElementTree as ET

import numpy as np
from PIL import Image


def check(value, what):
    if not value:
        raise ValueError(what)


def worker(exe, libraries, photo, threads, mode):
    env = dict(os.environ, LD_LIBRARY_PATH=os.pathsep.join(map(str, libraries)), LD_BIND_NOW="1")
    env.pop("LD_PRELOAD", None)
    with photo.open("rb") as f:
        r = subprocess.run([exe, str(threads), mode], env=env, stdin=f, capture_output=True, timeout=180)
    if r.returncode:
        raise ValueError((mode, r.returncode, r.stderr[-160:]))
    return r.stdout, r.stderr


def calibration(exif, xmp):
    # Independent TIFF reader. Pillow resolves the Exif IFD, not any tag
    # observed by searching for a MakerNote signature in the file.
    e = Image.Exif()
    e.load(exif[4 + int.from_bytes(exif[:4], "big") :])
    o = e.get(274)
    root = ET.fromstring(xmp)
    prefix = ".//{http://ns.apple.com/HDRGainMap/1.0/}HDRGainMap"
    version = int(root.findtext(prefix + "Version"))
    if version == 131072:
        return o, 2, np.float32(root.findtext(prefix + "Headroom"))
    check(version == 65536 and root.find(prefix + "Headroom") is None, "unexpected version")
    note = e.get_ifd(0x8769)[0x927C]
    check(note[:14] == b"Apple iOS\0\0\x01MM", "unexpected Apple MakerNote")
    values = {}
    for tag, kind, count, offset in struct.iter_unpack(
        ">HHII", note[16 : 16 + 12 * int.from_bytes(note[14:16], "big")]
    ):
        if tag in (33, 48):
            check(kind == 10 and count == 1 and tag not in values, "expected one SRATIONAL")
            num, den = struct.unpack_from(">ii", note, offset)
            values[tag] = np.float32(num / den)
    # Apple's Applying Apple HDR effect to your photos, Float arithmetic.
    a, b = values[33], values[48]
    if b <= np.float32(0.01):
        start, step = (1.8, 20) if a < 1 else (3, 70)
    else:
        start, step = (1.601, 0.101) if a < 1 else (2.303, 0.303)
    stops = np.float32(start) - np.float32(step) * b
    return o, 1, np.float32(2.0 ** max(0.0, float(stops)))


def plane(f, channels):
    ops = f.readline().decode().split()

    def read():
        w, h = map(int, f.readline().split())
        return np.frombuffer(f.read(w * h * channels), dtype=np.uint8).reshape(h, w, channels)

    stored, display = read(), read()
    expected = stored
    for op in ops:
        if op in ("r0", "r90", "r180", "r270"):
            expected = np.rot90(expected, int(op[1:]) // 90)
        elif op in ("m0", "m1"):
            expected = np.flip(expected, axis=int(op[1:]))
        else:
            raise ValueError("unexpected HEIF transform")
    check(np.array_equal(display, expected), "independent rotation")
    return ops, display


def axis(n, positions):
    coord = np.clip((positions + 0.5) / 2 - 0.5, 0, n - 1)
    low = coord.astype(np.intp)
    return low, np.minimum(low + 1, n - 1), coord - low


def centers(rgb, gain, headroom, actual):
    # Reference subpixel coordinates, with a separate nearest-neighbor control
    # to prove that the data distinguishes the two sampling conventions.
    h, w, _ = rgb.shape
    check((h, w) == (2 * gain.shape[0], 2 * gain.shape[1]), "unexpected map size")
    p = np.arange(256) / 255.0
    linear = np.where(p <= 0.04045, p / 12.92, ((p + 0.055) / 1.055) ** 2.4)
    x0, x1, fx = axis(w // 2, np.arange(w))
    total = max_diff = control = 0
    for start in range(0, h, 64):
        jy = np.arange(start, min(h, start + 64))[:, None]
        y0, y1, fy = axis(h // 2, jy)
        a = gain[y0, x0] * (1 - fx) + gain[y0, x1] * fx
        b = gain[y1, x0] * (1 - fx) + gain[y1, x1] * fx
        v = (a * (1 - fy) + b * fy) / 255.0
        # Gain is sampled in its encoded space before the inverse BT.709 transfer.
        control += np.count_nonzero(np.abs(v * 255 - gain[jy // 2, np.arange(w) // 2]) > 0.01)
        g = np.where(v < 0.081, v / 4.5, ((v + 0.099) / 1.099) ** (1 / 0.45))
        expected = (
            linear[rgb[start : start + 64]] * (1 + (headroom - 1) * g[:, :, None]) * (65535 / headroom)
        )
        diff = np.abs(
            actual[start : start + 64].astype(np.int32) - np.floor(expected + 0.5).astype(np.int32)
        )
        max_diff = max(max_diff, int(diff.max()))
        total += np.count_nonzero(diff)
    check(max_diff <= 1 and control > 0, ("center interpolation", max_diff))
    return total, max_diff, control


def compare(args, photo, seen):
    payload, _ = worker(args.reference, [args.de265, args.libheif], photo, 1, "orientation")
    f = BytesIO(payload)
    del payload
    orientation, version, headroom = calibration(f.read(int(f.readline())), f.read(int(f.readline())))
    base_ops, rgb = plane(f, 3)
    map_ops, y = plane(f, 1)
    check(not f.read(1) and map_ops == base_ops, "unexpected independent map orientation")
    check(
        {3: ["r180"], 5: ["r90", "m0"], 8: ["r90"]}.get(orientation) == base_ops,
        "unexpected Exif orientation",
    )
    fingerprint = sha256(rgb).digest()
    check(fingerprint not in seen, "duplicate RGB")
    seen.add(fingerprint)
    previous = None
    for workers in (1, 4):

        def decode(mode):
            return worker(args.rust, [args.sdk], photo, workers, mode)

        levels, meta = decode("map")
        mw, mh, ratio = meta.split()
        check(
            y.shape[:2] == (int(mh), int(mw))
            and math.isclose(float(ratio), float(headroom), rel_tol=2e-7),
            "map shape or calibration",
        )
        check(levels == memoryview(y).cast("B"), "Y8")
        check(decode("rgb")[0] == memoryview(rgb).cast("B"), "RGB8")
        hdr = np.frombuffer(decode("hdr")[0], dtype="<u2").reshape(rgb.shape)
        digest = sha256(hdr).digest()
        if previous is None:
            previous = digest
            result = centers(rgb, y[:, :, 0], float(headroom), hdr)
        check(previous == digest, "parallel composition")
        del hdr
    return (orientation, version), (rgb.shape[0] * rgb.shape[1], y.size, *result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("reference", "rust", "libheif", "de265", "sdk"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("photos", nargs="+", type=Path)
    args = parser.parse_args()
    groups = {}
    seen = set()
    for photo in args.photos:
        key, (pixels, samples, diffs, delta, control) = compare(args, photo, seen)
        stats = groups.setdefault(key, Counter())
        stats.update(photos=1, pixels=pixels, samples=samples, diffs=diffs, control=control)
        stats["max"] = max(delta, stats["max"])
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow(
        (
            "orientation xmp photos workers rgb_exact y8_exact map_samples rgb_pixels "
            "hdr16_values changed_vs_double max_delta changed_vs_nearest_y8 modes_equal"
        ).split()
    )
    for (orientation, version), stats in sorted(groups.items()):
        n = stats["photos"]
        for workers in (1, 4):
            out.writerow(
                (
                    orientation,
                    version,
                    n,
                    workers,
                    n,
                    n,
                    stats["samples"],
                    stats["pixels"],
                    3 * stats["pixels"],
                    stats["diffs"],
                    stats["max"],
                    stats["control"],
                    n,
                )
            )


if __name__ == "__main__":
    main()
