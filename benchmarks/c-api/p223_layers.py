#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Original C clients, standalone and joined alpha, and reverse ISO rendering."""

import argparse
import csv
from hashlib import sha256
import io
from itertools import product
from pathlib import Path
import tempfile

import numpy as np

from p182_grid import client, invoke, require
from p218_devices import report


def reference(bits):
    # Independent 85x99 raster. Crop to 79x91 and rotate counterclockwise.
    m = (1 << bits) - 1
    y, x = np.indices((99, 85))
    kind = (x + y * 3) % 19
    values = np.where(kind == 0, 0, np.where(kind == 1, m, (x * 29 + y * 53 + 7 * x * y) % m))
    raw = np.rot90(values[4:95, 2:81])
    expanded = raw[np.ix_(np.arange(144) * 79 // 144, np.arange(132) * 91 // 132)]
    # The native C plane always inherits the bit depth of the base.
    joined = (expanded << 2) | (expanded >> 6) if bits == 8 else expanded >> (bits - 10)
    hdr = (expanded * 65535 + m // 2) // m
    dtype = "u1" if bits == 8 else "<u2"
    return raw.astype(dtype), expanded.astype(dtype), joined.astype("<u2"), hdr


def plane(stream, data, bits):
    h, w = data.shape
    require(stream.readline() == f"{w},{h},{bits}\n".encode(), "unexpected alpha dimensions")
    encoded = data.tobytes()
    require(stream.read(len(encoded)) == encoded, "C alpha samples")


def compare(tmp, args):
    libs = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not libs[0].samefile(libs[1]), "two independent providers required")
    tests = list(product(("Pq-8", "Pq-10", "Hlg-10", "Hlg-12"), ("avif", "heic")))
    files = [
        args.layers / f"{name}.{codec}.{kind}" for name, codec in tests for kind in ("scaled", "control")
    ]

    def both(source):
        exe = client(tmp / Path(source).stem, source, args.prefix, libs)
        a, b = (invoke([exe, *files], lib) for lib in libs)
        require(a == b, f"{source} differs between providers")
        return a

    masks = io.BytesIO(both("p223_alpha.c"))
    layers = csv.DictReader(io.StringIO(both("p162_gain.c").decode()))
    seen = {}
    for name, codec in tests:
        transfer, bits = name.split("-")
        bits = int(bits)
        prem = int(bits == 10)
        raw, expanded, joined, hdr = reference(bits)
        path = args.layers / f"{name}.{codec}"
        require(Path(f"{path}.alpha").read_bytes() == expanded.tobytes(), "Rust native alpha")
        base, control = next(layers), next(layers)
        for kind, row, alpha in [("scaled", base, raw), ("control", control, expanded)]:
            require(row.pop("file") == f"{path}.{kind}", "incorrect input order")
            require(masks.readline() == f"{prem}\n".encode(), "prem flag")
            plane(masks, alpha, bits)
            plane(masks, joined, 10)
        require(base == control, "different base or gain samples")
        require(
            base["base_size"] == "132x144"
            and base["gain_size"] == "88x96"
            and base["base_bits"] == base["gain_bits"] == "10",
            "unexpected grid",
        )
        for stop in range(3):
            pixels = Path(f"{path}.s{stop}").read_bytes()
            image = np.frombuffer(pixels, "<u2").reshape(144, 132, 4)
            require(np.array_equal(hdr, image[:, :, 3]), "HDR normalized alpha")
            digests = (
                base["base_fnv64"],
                base["gain_fnv64"],
                sha256(expanded.tobytes()).hexdigest(),
                sha256(pixels).hexdigest(),
            )
            require(seen.setdefault((name, stop), digests) == digests, "lossless codec drift")
            yield [
                codec,
                transfer,
                bits,
                prem,
                "91x79",
                base["base_size"],
                base["gain_size"],
                stop,
                *digests,
            ]
    require(not masks.read(1) and next(layers, None) is None, "excess outputs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("prefix", "rust", "layers", "output"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(compare(Path(tmp), args))
    args.output.mkdir(parents=True, exist_ok=True)
    report(
        args.output,
        "p223-alpha",
        "codec transfer alpha_bits prem alpha_size base_size gain_size stops base_fnv64 gain_fnv64 native_alpha_sha256 rgba16_sha256",
        rows,
    )


if __name__ == "__main__":
    main()
