#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Round-trip both applications' actual output through each provider."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from p161_apps import pixels, require


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for arg in ("original", "rust", "grid", "output"):
        p.add_argument("--" + arg, type=Path, required=True)
    p.add_argument("--sdk-comparison", action="store_true",
                   help="record the libvips AVIF bitstream difference with the 3.8.2 SDK")
    args = p.parse_args()
    if args.sdk_comparison:
        require("aom 3.8.2" in (args.rust.parent / "BUILD.txt").read_text().splitlines(),
                "expected the SDK built with libaom 3.8.2 headers")
    providers = [args.original.absolute(), args.rust.absolute()]
    require(not (providers[0] / "libheif.so.1").samefile(providers[1] / "libheif.so.1"), "same library")
    require(sha256(args.grid.read_bytes()).hexdigest() ==
            "f24a3b6ae495605e179bd34ae282047dcc4581819eb53041db34c9fdb66648cd", args.grid)
    with TemporaryDirectory() as temp, args.output.open("w", newline="") as report:
        writer = csv.writer(report, lineterminator="\n")
        extra = " upstream_bytes upstream_sha256 same_file" if args.sdk_comparison else ""
        writer.writerow(("app format bytes sha256 magick_rgba8 vips_raw" + extra).split())
        for app in ("magick", "vips"):
            for fmt in ("heic", "avif"):
                expected = None
                for side, directory in enumerate(providers):
                    path = Path(temp) / f"{app}-{side}.{fmt}"
                    env = dict(os.environ, LD_BIND_NOW="1", LD_DEBUG="libs",
                               LD_LIBRARY_PATH=os.pathsep.join([str(directory), os.getenv("LD_LIBRARY_PATH", "")]))
                    env.pop("LD_PRELOAD", None)
                    cmd = (["magick", "-size", "96x64", "gradient:", "-depth", "8", "-quality", "85", path]
                           if app == "magick" else ["vips", "heifsave", args.grid, path, "--compression",
                                                    "hevc" if fmt == "heic" else "av1", "--Q", "75"])
                    run = subprocess.run(cmd, env=env, check=True, timeout=90, capture_output=True)
                    require(f"calling init: {directory}/libheif.so.1\n".encode() in run.stderr, directory)
                    raw = path.read_bytes()
                    row = [app, fmt, len(raw), sha256(raw).hexdigest()]
                    for reader in ("magick", "vips"):
                        a, b = [pixels(reader, path, lib) for lib in providers]
                        require(a[0] == "ok" and a == b, (app, reader, path))
                        row.append(a[2])
                    if side:
                        if args.sdk_comparison:
                            # With older headers the encoder cannot request auto-tiles.
                            # Require identical decoded bytes through both applications.
                            require(row[4:] == expected[4:], (row, expected))
                            if (app, fmt) != ("vips", "avif"):
                                require(row == expected, (row, expected))
                            writer.writerow([*row, *expected[2:4], int(row == expected)])
                        else:
                            require(row == expected, (row, expected))
                            writer.writerow(row)
                    else:
                        expected = row


if __name__ == "__main__":
    main()
