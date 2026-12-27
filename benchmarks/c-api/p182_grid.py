#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare C batch grids, native Grid/tili and independently tiled ISO layers."""
import argparse
import csv
import hashlib
import io
from pathlib import Path
import sys
import tempfile

from p162_layers import HERE, invoke


def require(ok, message):
    if not ok:
        raise ValueError(message)


def client(path, source, prefix, libraries, experimental=False):
    cc = ["cc"] if source.endswith(".c") else ["c++", "-std=c++17"]
    if experimental:
        cc.append("-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1")
    invoke([*cc, "-Wall", "-Wextra", "-Werror", "-I", prefix / "include",
            HERE / source, "-L", prefix / "lib", "-lheif", "-o", path])
    for lib in libraries:
        deps = invoke(["ldd", path], lib).decode()
        require(str(lib) in deps and "not found" not in deps, deps)
    return path


def planes(data, size, depths, prem, sub, tiled):
    stream = io.BytesIO(data)

    def descriptor():
        return tuple(map(int, stream.readline().split(b",")))

    require(descriptor() == (*size, int(bool(depths[1])), prem), "canvas flags")
    frames = []
    for _ in range(5 if tiled else 1):
        frame = []
        for channel in (0, 1, 2, 6):
            bits = depths[int(channel == 6)]
            if not bits:
                continue
            step = 2 if sub and channel in (1, 2) else 1
            w, h = ((d + step - 1) // step for d in ((64, 64) if tiled else size))
            require(descriptor() == (channel, w, h, bits), f"plane {channel} layout")
            n = w * h * (2 if bits > 8 else 1)
            raw = stream.read(n)
            require(len(raw) == n, "truncated plane")
            frame.append(raw)
        frames.append(frame)
    require(not stream.read(), "unexpected extra plane")
    require(frames[0] == frames[-1], "repeated bottom-right tile differs")


def original_samples(size, depth, mask, orientation, sub):
    """Reconstruct lossless planes independently, in displayed coordinates."""
    w, h = size
    raw = bytearray(f"{w},{h},1,0\n".encode())
    for channel in (0, 1, 2, 6):
        s = 2 if sub and channel in (1, 2) else 1
        cols, rows = (w + s - 1) // s, (h + s - 1) // s
        bits = mask if channel == 6 else depth
        raw.extend(f"{channel},{cols},{rows},{bits}\n".encode())
        tile = 64 // s
        for y in range(rows):
            for x in range(cols):
                u, v = (y, cols - 1 - x) if orientation == 6 else (x, y)
                slot = u // tile + 2 * (v // tile)
                value = (u % tile * 57 + v % tile * 39 + channel * 55 + slot * 193) % (1 << bits)
                raw.extend(value.to_bytes(1 if bits == 8 else 2, sys.byteorder))
    return raw


def compare(args, work):
    ref = (args.prefix / "lib/libheif.so.1").resolve(strict=True)
    exp = (args.experimental / "lib/libheif.so.1").resolve(strict=True)
    rust = args.rust.resolve(strict=True)
    for provider in (ref, exp, rust):
        table = invoke(["nm", "-D", "--defined-only", provider]).decode().splitlines()
        exports = {row.split()[-1] for row in table if row.split()[-1].startswith("heif_")}
        require(("heif_context_add_tiled_image" in exports) == (provider == exp),
                f"unexpected ABI in {provider}")
        if provider == rust:
            require(len(exports) == 466, "stable Rust ABI")
    require(not rust.samefile(ref), "independent providers required")
    exe = client(work / "grid", "p182_grid.cc", args.prefix, [ref, exp, rust])
    tili = client(work / "legacy", "p172_images.cc", args.experimental, [exp], True)
    inspect = client(work / "gain", "p162_gain.c", args.prefix, [ref, rust])
    records = []
    rejected = []

    def read(file, provider, mode, threads, sub):
        return invoke([exe, mode, file, "0", "0", "0", "0", str(threads),
                       str(int(sub))], provider)

    def verify(file, mode, writer, size, depth, mask, prem, sub=False,
               orientation=1, supplied=None, oracle=None):
        baseline = exp if mode == "tili" else ref
        expected = read(file, baseline, mode, 1, sub)
        planes(expected, size, (depth, mask), prem, sub, mode == "tili")
        if oracle is not None:
            require(expected == oracle, f"padded and visible outputs differ for {file}")
        for provider, threads in [(rust, 1), (rust, 4), (baseline, 4)]:
            actual = read(file, provider, mode, threads, sub)
            require(expected == actual, f"{file} {provider} {threads} mismatch")
        records.append((file.suffix[1:], mode, writer, *size, orientation,
                        "420" if sub else "444", depth, mask if supplied is None else supplied,
                        mask, prem, file.stat().st_size, hashlib.sha256(expected).hexdigest(),
                        "same", "same"))

    for fmt, codec in [("avif", "av1"), ("heic", "hevc")]:
        # Input codes and geometry are identical across the three writers.
        for case in [(123, 119, 8, 10, 1, 0), (123, 119, 10, 12, 6, 0),
                     (123, 119, 12, 10, 1, 0), (123, 119, 10, 10, 1, 0),
                     (65, 65, 10, 10, 1, 1)]:
            w, h, bits, alpha, orientation, sub = case
            size = (w, h) if orientation == 1 else (h, w)
            expected = original_samples(size, bits, alpha, orientation, sub)
            for provider, mode, tag in [(rust, "retry", "rust_batch"),
                                        (rust, "padded", "rust_incremental"),
                                        (ref, "padded", "libheif_incremental")]:
                file = work / f"{tag}.{fmt}"
                invoke([exe, mode, file, *map(str, case)], provider)
                verify(file, "grid", tag, size, bits, alpha, 0, sub,
                       orientation, oracle=expected)

            # 1.23.7 returns success on write with non-uniform inputs. Keep
            # these files out of the count of interoperable positive cases.
            file = work / f"reference_batch.{fmt}"
            invoke([exe, "batch", file, *map(str, case)], ref)
            row = [fmt, w, h, bits, alpha, orientation, "ok"]
            for provider, error in [(ref, "2/118"), (rust, "2/0")]:
                try:
                    read(file, provider, "grid", 1, sub)
                except RuntimeError as exc:
                    require(f": {error} " in str(exc), str(exc))
                    row.append(error)
                else:
                    raise ValueError(f"unexpected successful read of {file}")
            rejected.append(row)

        for mode in ("grid", "tili"):
            for bits, alpha in [(8, 10), (10, 12), (12, 10)]:
                file = args.samples / f"{mode}-{bits}-{alpha}.{fmt}"
                verify(file, mode, "rust_planar", (123, 119), bits, alpha, 1)
        for association in (1, 2):
            file = work / f"reference_tili.{fmt}"
            invoke([tili, "write", file, "tili", codec, "123", "119", str(association), "1"], exp)
            writer = "libheif_tili_" + ("straight" if association == 1 else "premultiplied")
            verify(file, "tili", writer, (123, 119), 8, 0, 0, True, supplied=8)

    files = [args.samples / f"iso-{kind}.{fmt}"
             for kind in ("hlg", "pq", "rotate-10", "rotate-12") for fmt in ("avif", "heic")]
    base = invoke([inspect, *files], ref)
    require(base == invoke([inspect, *files], rust), "ISO dimg RGBA comparison")
    gain = list(csv.reader(base.decode().splitlines()))
    require(len(gain) == 1 + len(files), "missing gain input")
    for file, row in zip(files, gain[1:]):
        expected = ("120x180", "80x120") if "rotate" in file.stem else ("132x130", "66x65")
        require((row[1], row[4]) == expected, f"ISO crop {file}")
        row[0] = file.name
    args.output.mkdir(parents=True, exist_ok=True)
    for name, data in [
        ("grid", [("format", "layout", "writer", "width", "height", "orientation",
                   "chroma", "depth", "input_alpha", "stored_alpha", "canvas_prem",
                   "bytes", "planes_sha256", "threads_1", "threads_4"), *records]),
        ("grid-reference", [("format", "width", "height", "depth", "alpha", "orientation",
                             "libheif_write", "libheif_decode", "rust_open"), *rejected]),
        ("grid-gain", gain),
    ]:
        with (args.output / f"{name}.csv").open("w", newline="") as dest:
            csv.writer(dest, lineterminator="\n").writerows(data)
        print(f"{name}: {len(data) - 1}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, required=True, help="libheif 1.23.7 stable install")
    parser.add_argument("--experimental", type=Path, required=True, help="libheif experimental install")
    parser.add_argument("--rust", type=Path, required=True, help="default Rust libheif.so")
    parser.add_argument("--samples", type=Path, required=True, help="HEIF_P18_GRID_OUTPUT directory")
    parser.add_argument("--output", type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp:
        compare(parser.parse_args(), Path(tmp))
