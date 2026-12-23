#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""ISO paired-image gain derivation. Write only aggregate comparison results."""
import argparse
import csv
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

import numpy as np


def metadata(data):
    # The C++ reference uses %.17g and Rust uses the shortest decimal.
    # Compare all parsed labels, item IDs and binary64 values bit-for-bit.
    values = [float(v) for v in data.split()]
    if len(values) not in (14, 24) or not all(map(math.isfinite, values)):
        raise ValueError("unexpected metadata")
    return struct.pack(f"<{len(values)}d", *values)


def metrics(reference, output, depth):
    if len(reference) != len(output) or not len(reference):
        raise ValueError("shape disagreement")
    dtype = "<u2" if depth == 16 else "u1"
    a = np.frombuffer(reference, dtype=dtype)
    b = np.frombuffer(output, dtype=dtype)
    n, absolute, squared, peak = len(a), 0, 0, 0
    step = 1 << 19
    for i in range(0, n, step):
        delta = np.abs(a[i:i+step].astype(np.int64) - b[i:i+step])
        absolute += int(delta.sum())
        squared += int(np.dot(delta, delta))
        peak = max(peak, int(delta.max()))
    psnr = 10 * math.log10(((1 << depth) - 1) ** 2 * n / squared) if squared else math.inf
    return dict(mae=f"{absolute / n:.8f}", max_abs=peak, psnr_db=f"{psnr:.6f}")


def rust_env(sdk):
    return dict(os.environ, LD_LIBRARY_PATH=str(sdk) + ":" + os.environ["LD_LIBRARY_PATH"])


def check(args, label, source, work, dimensions):
    w, h, channels, primaries, clipped = dimensions.strip().split(",")
    w, h, channels, clipped = map(int, (w, h, channels, clipped))
    if (label, primaries, w, h, channels) not in {
        ("P17", "DisplayP3", 3024, 4032, 1),
        ("T01", "Srgb", 3840, 2160, 3),
    }:
        raise ValueError("unexpected control image")

    def run(file, mode, worker):
        with open(file, "rb") as f:
            p = subprocess.run([args.bin / ("decode-" + worker), "1", mode], stdin=f,
                               capture_output=True,
                               env=rust_env(args.sdk) if worker == "rust" else None)
        if p.returncode:
            raise RuntimeError(f"{label} {worker} {mode} failed: {p.stderr[-350:]!r}")
        return p.stdout

    def pair(file, mode):
        a = run(file, mode, "original")
        d = run(file, mode, "rust")
        return d, metadata(a) == metadata(d) if mode == "meta" else a == d

    file = work / "output.heic"
    rgb = (work / "base.rgb").read_bytes()
    texture = (work / "texture.bin").read_bytes()
    target = (work / "target.rgb16").read_bytes()
    display, source_ok = pair(source, "display-hdr")
    if (not source_ok or len(target) != len(display) or len(target) != w*h*6
            or len(rgb) != w*h*3 or len(texture) != w*h*channels//4):
        raise ValueError("source mismatch")
    _, meta_ok = pair(file, "meta")
    row = dict(sample=label, width=w, height=h, channels=channels,
               gain_width=w//2, gain_height=h//2, source_primaries=primaries,
               clipped_sdr_components=clipped, hdr_stops=1, base_quality=90,
               gain_quality="lossless", encoded_bytes=file.stat().st_size,
               meta_binary64_equal=meta_ok)
    for kind, mode, before, depth in [
            ("rgb8", "rgb", rgb, 8), ("gain8", "map", texture, 8),
            ("linear_srgb16", "hdr", target, 16),
            ("linear_bt2020_16", "display-hdr", display, 16)]:
        after, same = pair(file, mode)
        row[kind + "_equal"] = same
        for key, v in metrics(before, after, depth).items():
            row[kind + "_" + key] = v
    row["verified"] = all(v for k, v in row.items() if k.endswith("_equal")) and row["gain8_max_abs"] == 0
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("p17", "t01", "bin", "derive", "sdk"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    ok = True
    writer = None
    for label, source, channels in [("T01", args.t01, 3), ("P17", args.p17, 1)]:
        with tempfile.TemporaryDirectory() as folder:
            dimensions = subprocess.check_output(
                [args.derive, source, folder, str(channels)], env=rust_env(args.sdk), text=True
            )
            row = check(args, label, source, Path(folder), dimensions)
            if writer is None:
                writer = csv.DictWriter(sys.stdout, list(row), lineterminator="\n")
                writer.writeheader()
            writer.writerow(row)
            sys.stdout.flush()
            ok &= row["verified"]
    sys.exit(int(not ok))


if __name__ == "__main__":
    main()
