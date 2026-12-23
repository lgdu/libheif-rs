#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Full-resolution ISO controls. Write only aggregate comparison results."""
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
    w, h, mw, mh, channels, primaries, clipped = dimensions.strip().split(",")
    w, h, mw, mh, channels, clipped = map(int, (w, h, mw, mh, channels, clipped))
    if (label, primaries, w, h, mw, mh, channels) not in {
        ("P17", "DisplayP3", 3024, 4032, 1512, 2016, 1),
        ("T01", "Srgb", 3840, 2160, 1920, 1080, 3),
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
        return d, a == d, metadata(a) == metadata(d) if mode == "meta" else None

    original, _, agree = pair(source, "meta")
    hdr, hdr_agree, _ = pair(source, "display-hdr")
    rgb = (work / "source.rgb").read_bytes()
    gain = (work / "source.gain").read_bytes()
    if not (agree and hdr_agree and len(hdr) == w*h*6 and len(rgb) == w*h*3
            and len(gain) == mw*mh*channels):
        raise ValueError("source mismatch")
    if run(source, "map", "original") != gain:
        raise ValueError("source map disagreement")

    for q, g in [("90", "90"), ("80", "80"), ("90", "L")]:
        file = work / f"{q}-{g}.heic"
        row = dict(sample=label, base_quality=q, gain_quality=g, width=w, height=h,
                   gain_width=mw, gain_height=mh, channels=channels, source_primaries=primaries,
                   clipped_components=clipped, source_bytes=source.stat().st_size,
                   encoded_bytes=file.stat().st_size)
        payload, text_equal, value_equal = pair(file, "meta")
        row.update(meta_text_equal=text_equal, meta_binary64_equal=value_equal,
                   curve_preserved=metadata(payload)[24:] == metadata(original)[24:])
        for kind, mode, before, depth in [
                ("rgb8", "rgb", rgb, 8), ("gain8", "map", gain, 8),
                ("hdr16", "display-hdr", hdr, 16)]:
            after, same, _ = pair(file, mode)
            row[kind + "_equal"] = same
            for key, v in metrics(before, after, depth).items():
                row[kind + "_" + key] = v
        row["verified"] = all(row[key] for key in (
            "meta_binary64_equal", "curve_preserved", "rgb8_equal", "gain8_equal", "hdr16_equal"
        )) and (g != "L" or row["gain8_max_abs"] == 0)
        yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--p17", type=Path, required=True)
    parser.add_argument("--t01", type=Path, required=True)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--transcode", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    ok = True
    writer = None
    for label, source in [("T01", args.t01), ("P17", args.p17)]:
        with tempfile.TemporaryDirectory() as folder:
            dimensions = subprocess.check_output(
                [args.transcode, source, folder], env=rust_env(args.sdk), text=True
            )
            for row in check(args, label, source, Path(folder), dimensions):
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, list(row), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(row)
                sys.stdout.flush()
                ok &= row["verified"]
    sys.exit(int(not ok))


if __name__ == "__main__":
    main()
