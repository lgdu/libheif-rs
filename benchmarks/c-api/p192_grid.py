#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check P19.2 nested images and verify the P18.2 rejected grids independently."""
import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile

from p182_grid import HERE, client, invoke, original_samples, require


def probe(path):
    # A default ffmpeg decode would select just the first tile.
    # Inspect the stream group's coded extent and visible canvas instead.
    try:
        result = invoke(["ffprobe", "-v", "error", "-of", "json", "-show_stream_groups", path])
    except RuntimeError as exc:
        require("error reading header" in str(exc), str(exc))
        return "header rejected"
    group = json.loads(result)["stream_groups"][0]
    require(group["type"] == "Tile Grid" and group["nb_streams"] == 4, group)
    grid = group["components"][0]
    return "{coded_width}x{coded_height}/{width}x{height}".format(**grid)


def strict(reader, path):
    return invoke([reader, path]).decode().strip().rstrip(":")


def compare(args, work):
    ref = (args.prefix / "lib/libheif.so.1").resolve(strict=True)
    rust = args.rust.resolve(strict=True)
    require(not ref.samefile(rust), "independent providers required")
    grid = client(work / "grid", "p182_grid.cc", args.prefix, [ref, rust])
    gain = client(work / "gain", "p162_gain.c", args.prefix, [ref, rust])
    reader = work / "avif"
    invoke(["cc", "-Wall", "-Wextra", "-Werror", "-I", args.avif / "source/include",
            HERE / "p192_avif.c", args.avif / "build/libavif.a", "-ldav1d",
            "-pthread", "-lm", "-o", reader])
    if args.samples is None:
        for fmt in ("avif", "heic"):
            invoke([grid, "padded", work / f"tile.{fmt}", "123", "119", "10", "10", "1", "0"], ref)
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "p192"], check=True,
                       env=dict(os.environ, HEIF_P19_GRID_INPUT=str(work),
                                HEIF_P19_GRID_OUTPUT=str(work)))
    cases = args.samples or work
    samples = []
    third_party = []

    def read(path, provider, threads=1, sub=0):
        return invoke([grid, "grid", path, "0", "0", "0", "0", str(threads), str(sub)], provider)

    def match(name):
        file = cases / f"{name}.{fmt}"
        if "gain" in name:
            def digest(provider):
                line = invoke([gain, file], provider).splitlines()[1]
                return line.split(b",", 1)[1]
            result = digest(ref)
            require(result == digest(rust), name)
            mode = "base+gain RGBA16 FNV64"
        else:
            result = read(file, ref)
            for provider, threads in [(rust, 1), (rust, 4), (ref, 4)]:
                require(result == read(file, provider, threads), f"{name} {provider} {threads}")
            mode = "444 planes"
        samples.append([fmt, name, mode, hashlib.sha256(result).hexdigest(), "same"])
        return result

    for fmt in ("avif", "heic"):
        for bits in (8, 10, 12):
            name = f"odd422-{bits}"
            decoded = match(name)
            require(decoded == match(f"direct422-{bits}"), f"direct Grid {bits}")
            stream = io.BytesIO(decoded)
            require(stream.readline() == b"121,119,0,0\n", name)
            data = bytearray()
            for p in range(3):
                require(stream.readline() == f"{p},121,119,{bits}\n".encode(), name)
                data.extend(stream.read(121 * 119 * (1 + (bits > 8))))
            require(not stream.read() and data == (cases / f"{name}.{fmt}.yuv").read_bytes(), name)
        for prem in ("false", "true"):
            require(match(f"overlay-{prem}") == match(f"flat-{prem}"), f"mask {prem}")
            require(match(f"gain-{prem}") == match(f"refgain-{prem}"), f"gain {prem}")
        oracle = original_samples((123, 119), 10, 10, 1, 0)
        require(match("tile") == oracle, f"tile prem {fmt}")
        require(match("canvas") == oracle.replace(b",1,0\n", b",1,1\n", 1), f"canvas prem {fmt}")
        if fmt == "avif":
            require(strict(reader, cases / "canvas.avif") == "123x119,10,1,1", "strict positive control")

        for case in [(123, 119, 8, 10, 1, 0), (123, 119, 10, 12, 6, 0),
                     (123, 119, 12, 10, 1, 0), (123, 119, 10, 10, 1, 0),
                     (65, 65, 10, 10, 1, 1)]:
            w, h, bits, alpha, direction, sub = case
            for writer, mode in [(ref, "batch"), (rust, "retry")]:
                file = work / f"{mode}.{fmt}"
                invoke([grid, mode, file, *map(str, case)], writer)
                status = probe(file)
                if writer == ref:
                    expected = f"{w}x{h}/128x128" if fmt == "avif" else "header rejected"
                    for provider, err in [(ref, "2/118"), (rust, "2/0")]:
                        try:
                            read(file, provider, sub=sub)
                        except RuntimeError as exc:
                            require(f": {err} " in str(exc), str(exc))
                        else:
                            raise ValueError(f"unexpected successful read: {file}")
                else:
                    expected = f"128x128/{w}x{h}"
                    size = (h, w) if direction == 6 else (w, h)
                    oracle = original_samples(size, bits, alpha, direction, sub)
                    require(read(file, ref, sub=sub) == read(file, rust, sub=sub) == oracle, case)
                require(status == expected, (case, status, expected))
                raw = branded = ""
                if fmt == "avif":
                    raw = strict(reader, file)
                    require(raw == "Invalid ftyp", raw)
                    # The C writers emit generic mif1. Diagnostic copy only:
                    # change the major brand in place, no offsets or pixels.
                    packet = file.read_bytes()
                    require(packet[4:12] == b"ftypmif1", "unexpected brand")
                    temp = work / "branded.avif"
                    temp.write_bytes(packet[:8] + b"avif" + packet[12:])
                    branded = strict(reader, temp)
                    if writer == ref:
                        require("mismatched tiles" in branded, branded)
                    elif bits != alpha:
                        require("Alpha plane dimensions" in branded, branded)
                    elif sub:
                        require("shall be even" in branded, branded)
                    else:
                        require(branded == "123x119,10,1,0", branded)
                third_party.append([fmt, "libheif" if writer == ref else "rust",
                                    *case, status, raw, branded])
    args.output.mkdir(exist_ok=True, parents=True)
    for name, header, rows in [
        ("grid", ["format", "case", "comparison", "sha256", "libheif_vs_rust"], samples),
        ("grid-third", ["format", "writer", "w", "h", "bits", "alpha", "orientation", "420",
                        "ffprobe_coded/display", "libavif", "libavif_brand_copy"], third_party),
    ]:
        with (args.output / f"{name}.csv").open("w", newline="") as dest:
            csv.writer(dest, lineterminator="\n").writerows([header, *rows])
        print(f"{name}: {len(rows)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, required=True, help="libheif 1.23.7 install")
    parser.add_argument("--rust", type=Path, required=True, help="Rust libheif.so")
    parser.add_argument("--avif", type=Path, required=True, help="libavif source/ and build/ parent")
    parser.add_argument("--samples", type=Path, help="reuse prepared p192 fixtures instead of running Cargo")
    parser.add_argument("--output", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        compare(parser.parse_args(), Path(tmp))
