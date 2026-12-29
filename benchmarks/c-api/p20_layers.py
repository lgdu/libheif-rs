#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Independent base, mask and gain grids from the tile writer and libavif."""
import argparse
import csv
from hashlib import sha256
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile

from p162_layers import HERE
from p182_grid import client, invoke, require

SIZES = {"edge": (132, 130), "crop": (128, 126), "rotate": (130, 132), "inline": (128, 128)}
OTHER = {
    "color_grid_alpha_grid_gainmap_nogrid": (512, 600, 64, 80),
    "color_grid_gainmap_different_grid": (512, 600, 128, 160),
    "color_nogrid_alpha_nogrid_gainmap_grid": (128, 200, 128, 160),
    "unsupported_gainmap_writer_version_with_extra_bytes": (100, 100, 50, 50),
}


def verify_apple(exe, libs, root, name, w, h):
    path = root / f"apple-{name}.heic"
    raw = [invoke([exe, path, cpus], lib) for lib in libs for cpus in ("1", "4")]
    require(all(buf == raw[0] for buf in raw), f"{path} Apple XMP, gain or base differs")
    header, data = raw[0].split(b"\n", 1)
    _, alpha, prem, size = map(int, header.split())
    require(alpha == 1 and prem == 0 and size > 0 and len(data) == size + w*h//4 + w*h*4, path)
    texture = data[size:size + w*h//4]
    base = data[size + w*h//4:]
    return (path.name, "tile", "Apple", f"{w}x{h}", f"{w//2}x{h//2}", "RGBA8,Y8",
            "sha256", sha256(base).hexdigest(), sha256(texture).hexdigest())


def verify(args, root):
    libs = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not libs[0].samefile(libs[1]), "independent providers required")
    apple = client(root / "apple", "p20_apple.c", args.prefix, libs)
    iso = client(root / "iso", "p162_gain.c", args.prefix, libs)
    manifest = json.loads((HERE.parent / "avif-gain/official.json").read_text())["libavif"]
    corpus = args.avif.resolve() / "source/tests/data"
    for key in OTHER:
        path = corpus / f"{key}.avif"
        require(sha256(path.read_bytes()).hexdigest() == manifest["samples"][f"tests/data/{path.name}"], path)
    subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic", "--features",
                    "encode", "--lib", "gain::tests::layers::", "--", "--include-ignored"],
                   check=True, env=dict(os.environ, HEIF_P20_LAYERS_OUTPUT=str(root),
                                        HEIF_P20_LAYER_INPUT=str(corpus)))
    files = {root / f"{label}.{ext}": (w, h, w//2, h//2)
             for label, (w, h) in SIZES.items() for ext in ("avif", "heic")}
    files.update({corpus / f"{name}.avif": size for name, size in OTHER.items()})
    first, second = (invoke([iso, *files], lib) for lib in libs)
    require(first == second, "one or more ISO base or gain planes differ")
    seen = {}
    for row, (path, (w, h, gw, gh)) in zip(csv.DictReader(io.StringIO(first.decode())), files.items(), strict=True):
        require(row["file"] == str(path) and row["base_size"] == f"{w}x{h}" and
                row["gain_size"] == f"{gw}x{gh}" and row["base_bits"] == row["gain_bits"] == "10", row)
        hashes = row["base_fnv64"], row["gain_fnv64"]
        require(seen.setdefault(path.stem, hashes) == hashes, f"{path} lossless codecs differ")
        writer = "libavif corpus" if path.parent == corpus else "tile"
        yield (path.name, writer, "ISO", row["base_size"], row["gain_size"], "RGBA10,RGBA10", "fnv64", *hashes)
    for name, (w, h) in SIZES.items():
        if name != "inline":
            yield verify_apple(apple, libs, root, name, w, h)


def main():
    parser = argparse.ArgumentParser()
    for field in ("prefix", "rust", "avif", "output"):
        parser.add_argument("--" + field, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(verify(args, Path(tmp)))
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(("file", "source", "map", "base_size", "gain_size", "planes", "hash", "base", "gain"))
        writer.writerows(rows)
    print(f"{len(rows)} independent grid files matched libheif, including {len(OTHER)} from libavif")


if __name__ == "__main__":
    main()
