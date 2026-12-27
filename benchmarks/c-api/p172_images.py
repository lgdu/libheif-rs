#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare native YUV(A) for edge tiles, alpha, pyramids and nested apertures."""
import argparse
import csv
import hashlib
from pathlib import Path
import tempfile

from p162_layers import HERE, invoke


def yuv(w, h, alpha):
    return w * h * (2 if alpha else 1) + 2 * ((w + 1) // 2) * ((h + 1) // 2)


def compare(args, work):
    libs = {"upstream": (args.prefix / "lib/libheif.so.1").resolve(strict=True),
            "rust": args.rust.resolve(strict=True),
            "stable": args.stable.resolve(strict=True)}
    exes = {}
    for name, lib in libs.items():
        stable = name == "stable"
        exe = work / ("stable-client" if stable else "client")
        if not exe.exists():
            flag = "-DP172_STABLE=1" if stable else "-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1"
            invoke(["c++", "-std=c++17", "-Wall", "-Wextra", "-Werror", flag,
                    "-I", args.prefix / "include", HERE / "p172_images.cc",
                    "-L", args.prefix / "lib", "-lheif", "-o", exe])
        exes[name] = exe
        loaded = invoke(["ldd", exe], lib).decode()
        if str(lib) not in loaded or "not found" in loaded:
            raise ValueError(loaded)
        symbols = invoke(["nm", "-D", "--defined-only", lib]).decode()
        if ("heif_context_add_tiled_image" in symbols) == stable:
            raise ValueError(f"unexpected experimental ABI: {lib}")
    if any(libs[a].samefile(libs[b]) for a in libs for b in libs if a != b):
        raise ValueError("independent shared libraries required")

    records = []
    labels = ("opaque", "straight", "premultiplied")

    def run(provider, action, path, mode, codec, w, h, alpha, pad=False):
        return invoke([exes[provider], action, path, mode, codec,
                       str(w), str(h), str(alpha), str(int(pad))], libs[provider])

    def verify(path, mode, codec, w, h, alpha, writer, control, tag=None):
        # Upstream experimental tili writes no auxiliary item, even when
        # save_alpha_channel was explicitly enabled. Both readers must agree.
        actual = 0 if writer == "upstream" and mode == "tili" else alpha
        expected = yuv(w, h, actual)
        if mode == "tili":
            expected = 5 * yuv(64, 64, actual)
        if mode == "pymd":
            expected = 2 * sum(yuv(n, n, 0) for n in (64, 128, 256))
        ref = run("upstream", "read", path, mode, codec, w, h, actual)
        if len(ref) != expected:
            raise ValueError(f"plane length mismatch for {mode}, {codec}")
        providers = ("rust",) if mode == "pymd" else ("rust", "stable")
        for reader in providers:
            pixels = run(reader, "read", path, mode, codec, w, h, actual)
            if ref != pixels:
                raise ValueError(f"{reader} pixel mismatch for {path}")
        records.append((tag or mode, codec, w, h, writer, labels[alpha], labels[actual],
                        control, path.stat().st_size, expected, hashlib.sha256(ref).hexdigest(),
                        "same", "same" if "stable" in providers else "not_applicable"))

    for codec in ("av1", "hevc"):
        for mode in ("grid", "tili"):
            for alpha in range(3):
                for w, h in ((65, 65), (123, 119)):
                    case = mode, codec, w, h, alpha
                    path, control = work / "edge.heif", work / "padded.heif"
                    run("rust", "write", path, *case)
                    run("rust", "write", control, *case, pad=True)
                    if path.read_bytes() != control.read_bytes():
                        raise ValueError(f"edge extension mismatch {case}")
                    if mode == "grid":
                        run("stable", "write", control, *case)
                        if path.read_bytes() != control.read_bytes():
                            raise ValueError(f"stable grid mismatch {case}")
                    verify(path, *case, "rust", "padded_bytes_same")
                run("upstream", "write", path, *case, pad=True)
                verify(path, *case, "upstream", "caller_padded")

        for writer in ("upstream", "rust"):
            path = work / f"{writer}.heif"
            case = "pymd", codec, 256, 256, 0
            run(writer, "write", path, *case)
            verify(path, *case, writer, "two_groups")

        leaf = work / "leaf.heif"
        run("rust", "write", leaf, "leaf", codec, 96, 96, 0)
        invoke([args.derived.resolve(strict=True), leaf, work])
        for name in ("even", "odd"):
            verify(work / f"{name}.heif", "derived", codec, 148, 144, 0,
                   "rust", "six_crops", f"derived_{name}")
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, required=True, help="1.23.7 experimental prefix")
    parser.add_argument("--rust", type=Path, required=True, help="experimental-images libheif.so")
    parser.add_argument("--stable", type=Path, required=True, help="default Rust libheif.so")
    parser.add_argument("--derived", type=Path, required=True, help="p172_images example binary")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as name:
        records = compare(args, Path(name))
    with args.output.open("w", newline="") as stream:
        out = csv.writer(stream, lineterminator="\n")
        out.writerow(["type", "codec", "width", "height", "writer", "input", "stored",
                      "control", "file_bytes", "plane_bytes", "plane_sha256",
                      "experimental_read", "stable_read"])
        out.writerows(records)
    changed = sum(row[5] != row[6] for row in records)
    print(f"{len(records)} matching reads, {changed} upstream writes omitted alpha")


if __name__ == "__main__":
    main()
