#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build each C provider and exercise it from the same installed-header client."""
import argparse
import csv
import os
from pathlib import Path
from subprocess import run

ROOT = Path(__file__).resolve().parents[2]
CODECS = ("LIBDE265", "X265", "DAV1D", "AOM_ENCODER")


def check(work, source, prefix, target, out):
    work.mkdir(parents=True, exist_ok=True)
    client = work / "client"
    run(["cc", "-std=c11", "-Wall", "-Werror", "-I" + str(prefix / "include"),
         ROOT / "benchmarks/c-api/p156_provider.c", "-L" + str(prefix / "lib"), "-lheif", "-o", client], check=True)
    def probe(base, mask):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{base}:{os.getenv('LD_LIBRARY_PATH', '')}",
                   LIBHEIF_PLUGIN_PATH=str(work / "no-modules"))
        result = run([client, mask], env=env, text=True, capture_output=True, check=True)
        assert result.stdout.strip() == f"1.23.7 {mask} ok"
    probe(prefix / "lib", "1111")
    results = []
    for mask in ("0000", "0111", "1011", "1101", "1110", "1111"):
        build = work / "configure"
        options = [f"-DWITH_{key}={int(value)}" for key, value in zip(CODECS, mask)]
        run(["cmake", "-S", ROOT, "-B", build, "-DCMAKE_BUILD_TYPE=Debug",
             "-DWITH_EXAMPLES=OFF", "-DENABLE_PLUGIN_LOADING=OFF",
             f"-DLIBHEIF_SOURCE={source}", f"-DCARGO_TARGET_DIR={target}", *options], check=True)
        run(["cmake", "--build", build], check=True)
        probe(build / "provider", mask)
        results.append((*mask, "pass", "pass", "pass"))
    with out.open("w") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow((*CODECS, "have", "descriptors", "get_encoder"))
        w.writerows(results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "source", "prefix", "target", "output"):
        parser.add_argument("--" + name, required=True, type=lambda v: Path(v).resolve())
    args = parser.parse_args()
    check(args.work, args.source, args.prefix, args.target, args.output)
