#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Linux interop for the four optional libheif 1.23.7 tili/pymd exports."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def invoke(cmd, lib=None):
    env = os.environ.copy()
    if lib:
        env["LD_PRELOAD"] = str(lib)
    result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            timeout=60, env=env, check=False)
    if result.returncode:
        raise RuntimeError(f"{cmd} with {lib}: status {result.returncode} "
                           f"{result.stderr.decode(errors='replace')[-500:]}")
    return result.stdout


def compare(args, work):
    lib = {"upstream": (args.prefix / "lib/libheif.so.1").resolve(strict=True),
           "rust": args.rust.resolve(strict=True)}
    if lib["upstream"].samefile(lib["rust"]):
        raise ValueError("comparison requires independent providers")
    exe = work / "client"
    invoke(["c++", "-std=c++17", "-Wall", "-Wextra", "-Werror",
            "-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1", "-I", args.prefix / "include",
            HERE / "p162_layers.cc", "-L", args.prefix / "lib", "-lheif", "-o", exe])
    for provider in lib.values():
        # Prove that the loader resolves the client's dependency to this file.
        libs = invoke(["ldd", exe], provider).decode()
        if str(provider) not in libs or "not found" in libs:
            raise ValueError(libs)
    records = []
    for codec in ["av1", "hevc"]:
        for mode, offset, size in [("pymd", 0, 0), ("grid", 0, 0)] + [
            ("tili", offset, size) for offset in (32, 40, 48, 64) for size in (24, 32)
        ]:
            expected = {"pymd": 21, "grid": 5, "tili": 5}[mode] * 6144
            for writer in lib:
                if mode == "grid" and writer == "upstream":
                    # 1.23.7 experimental build did not complete this write.
                    continue
                file = work / f"{mode}-{codec}-{offset}-{size}-{writer}.heif"
                params = [file, mode, codec, str(offset), str(size)]
                invoke([exe, "write", *params], lib[writer])
                reference = invoke([exe, "read", *params], lib["upstream"])
                actual = invoke([exe, "read", *params], lib["rust"])
                if reference != actual or len(reference) != expected:
                    raise ValueError(f"visible Y/U/V mismatch in {file}")
                records.append((mode, codec, offset, size, writer, file.stat().st_size,
                                len(actual), hashlib.sha256(actual).hexdigest(), "same"))
    if args.official:
        file = args.official / "libavif/tests/data/pyramid_pymd.avif"
        params = [exe, "read", file, "official", "av1", "0", "0"]
        reference = invoke(params, lib["upstream"])
        actual = invoke(params, lib["rust"])
        if reference != actual or len(reference) != 21 * 128 * 128 * 3 // 2:
            raise ValueError(f"official pyramid mismatch in {file}")
        records.append(("pymd", "av1", 0, 0, "libavif", file.stat().st_size,
                        len(actual), hashlib.sha256(actual).hexdigest(), "same"))
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, required=True,
                        help="libheif 1.23.7 experimental install prefix")
    parser.add_argument("--rust", type=Path, required=True,
                        help="Rust shared provider with experimental-images")
    parser.add_argument("--official", type=Path, help="root with libavif/tests/data")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as name:
        records = compare(args, Path(name))
    with args.output.open("w", newline="") as stream:
        out = csv.writer(stream, lineterminator="\n")
        out.writerow(["type", "codec", "offset_bits", "size_bits", "writer",
                      "file_bytes", "yuv_bytes", "yuv_sha256", "result"])
        out.writerows(records)
    print(f"{len(records)} files read identically by upstream and Rust")


if __name__ == "__main__":
    main()
