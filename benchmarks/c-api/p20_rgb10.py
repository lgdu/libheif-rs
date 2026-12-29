#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read RGB10 gain images with both C providers and strict libavif."""
import argparse
from array import array
import csv
from functools import lru_cache
import io
import os
from pathlib import Path
from struct import pack
import subprocess
import tempfile

from p162_layers import HERE
from p182_grid import client, invoke, require

MAPS = {"equal": (144, 132), "half": (72, 66), "quarter": (36, 33),
        "three-halves": (96, 88), "fraction": (60, 55), "larger": (192, 176),
        "two-axes": (18, 264), "edge-ratios": (288, 17)}


@lru_cache(maxsize=None)
def texture(w, h, turn):
    """Independent packed display digest and raw native-endian planes."""
    def code(n):
        if n % 53 in (0, 1):
            return 1023 * (n % 53)
        return (n * 197 + n // 91 * 13) % 1024

    planes = [array("H", (code(i*3 + k) for i in range(w*h))) for k in range(3)]
    digest = 14695981039346656037
    for i in range(w*h):
        j = (i % h) * w + w - 1 - i // h if turn else i
        for byte in pack("<4H", *(p[j] for p in planes), 1023):
            digest = (digest ^ byte) * 1099511628211 % (1 << 64)
    return f"{digest:016x}", b"".join(p.tobytes() for p in planes)


def samples(root):
    for ext in ("heic", "avif"):
        for prefix in (("", "strict-") if ext == "avif" else ("",)):
            for name, size in MAPS.items():
                if (size[0] > 144 or size[1] > 132) and ext == "heic":
                    continue
                for layout in ("flat", "grid"):
                    yield root / f"{prefix}{name}-{layout}.{ext}", (*size, False)
            yield root / f"{prefix}rotated.{ext}", (80, 80, True)


def read_avif(exe, path, w, h, turn, expected):
    result = subprocess.run([exe, path], capture_output=True, timeout=60, check=False)
    if not path.name.startswith("strict-"):
        reason = b"Rotation property mismatch" if turn else b"alpha"
        require(result.returncode == 1 and reason.lower() in result.stderr.lower(), (path, result.stderr))
        return "rotation differs" if turn else "alpha depth differs"
    require(result.returncode == 0, (path, result.stderr))
    header, planes = result.stdout.split(b"\n", 1)
    size = (128, 128) if turn else (144, 132)
    require(tuple(map(int, header.split())) == (*size, 8, int(not turn), w, h, int(turn)), header)
    require(planes == expected, f"{path} libavif stored RGB10 differs")
    return "planes exact"


def verify(args, root):
    libs = [(args.prefix / "lib/libheif.so.1").resolve(strict=True), args.rust.resolve(strict=True)]
    require(not libs[0].samefile(libs[1]), "independent providers required")
    iso = client(root / "iso", "p162_gain.c", args.prefix, libs)
    strict = root / "avif"
    invoke(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
            "-I", args.avif / "source/include", HERE / "p20_rgb10.c",
            args.avif / "build/libavif.a", "-ldav1d", "-pthread", "-lm", "-o", strict])
    if not args.samples:
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-avif", "-p", "heif-heic",
                        "--features", "encode", "--lib", "gain::tests::wide::"],
                       check=True, env=dict(os.environ, HEIF_P20_RGB10_OUTPUT=str(root)))
    files = dict(samples(args.samples or root))
    original, rust = (invoke([iso, *files], lib) for lib in libs)
    require(original == rust, "decoded base or gain differs from libheif")
    seen = {}
    for row, (path, (w, h, turn)) in zip(csv.DictReader(io.StringIO(original.decode())), files.items(), strict=True):
        size = "128x128" if turn else "144x132"
        require(row["file"] == str(path) and row["base_size"] == size and row["gain_size"] == f"{w}x{h}"
                and row["base_bits"] == row["gain_bits"] == "10", row)
        digest, expected = texture(w, h, turn)
        require(row["gain_fnv64"] == digest, f"{path} unexpected displayed gain samples")
        alpha = 0 if turn else 8 if path.name.startswith("strict-") else 10
        require(seen.setdefault(alpha, row["base_fnv64"]) == row["base_fnv64"], path)
        status = read_avif(strict, path, w, h, turn, expected) if path.suffix == ".avif" else ""
        yield (path.name, size, alpha, row["gain_size"], row["base_fnv64"], digest, status)


def main():
    parser = argparse.ArgumentParser()
    for name in ("prefix", "avif", "rust", "output", "samples"):
        parser.add_argument("--" + name, type=Path, required=name != "samples")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(verify(args, Path(tmp)))
    with args.output.open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(("file", "base", "alpha_depth", "gain", "base_rgba10_fnv64", "gain_rgba10_fnv64", "libavif"))
        out.writerows(rows)
    print(f"{len(rows)} RGB10 gain textures matched both libheif readers, "
          f"{sum(r[-1] == 'planes exact' for r in rows)} strict libavif reads")


if __name__ == "__main__":
    main()
