#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare AV1 tile controls across libheif builds with different libaom headers."""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from p161_apps import pixels, require


def inspect(path):
    raw = path.read_bytes()
    pos = 0
    media = []
    while pos < len(raw):
        size = int.from_bytes(raw[pos:pos+4], "big")
        require(8 <= size <= len(raw) - pos, "expected a short box")
        if raw[pos+4:pos+8] == b"mdat":
            media.append(raw[pos+8:pos+size])
        pos += size
    require(len(media) == 1, "expected one mdat")
    p = subprocess.run(["ffmpeg", "-nostdin", "-i", path, "-map", "0:v", "-c", "copy",
                        "-bsf:v", "trace_headers", "-f", "null", "-"],
                       capture_output=True, check=True, text=True, timeout=60)
    fields = []
    for name in ("tile_cols_log2", "tile_rows_log2", "base_q_idx"):
        values = re.findall(rf"\b{name}\s+[01]+\s+= (\d+)", p.stderr)
        require(len(values) == 1, (path, name))
        fields.append(int(values[0]))
    return [len(raw), sha256(raw).hexdigest(), len(media[0]), sha256(media[0]).hexdigest(), *fields]


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("prefix", "rust", "sdk", "grid", "output"):
        cli.add_argument("--" + name, required=True, type=Path)
    args = cli.parse_args()
    require(sha256(args.grid.read_bytes()).hexdigest() ==
            "f24a3b6ae495605e179bd34ae282047dcc4581819eb53041db34c9fdb66648cd", args.grid)
    providers = {"upstream": args.prefix / "lib", "rust": args.rust, "sdk": args.sdk}
    providers = {k: v.resolve() for k, v in providers.items()}
    require(len({(v / "libheif.so.1").resolve(strict=True) for v in providers.values()}) == 3,
            "three different providers required")
    results = []
    expected = {}
    first = {}
    with TemporaryDirectory() as tmp:
        exe = Path(tmp) / "tiles"
        subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                        "-I" + str(args.prefix / "include"), Path(__file__).with_suffix(".c"),
                        "-L" + str(providers["upstream"]), "-lheif", "-o", exe], check=True)
        for name, lib in providers.items():
            env = dict(os.environ, LD_BIND_NOW="1", LD_DEBUG="libs",
                       LD_LIBRARY_PATH=os.pathsep.join([str(lib), os.getenv("LD_LIBRARY_PATH", "")]))
            env.pop("LD_PRELOAD", None)
            paths = [Path(tmp) / f"{name}-{x}.avif" for x in ("off", "on", "vips")]
            for command in ([exe, args.grid, *paths[:2]],
                            ["vips", "heifsave", args.grid, paths[2], "--compression", "av1", "--Q", "75"]):
                run = subprocess.run(command, env=env, check=True, timeout=90, capture_output=True)
                require(f"calling init: {lib}/libheif.so.1\n".encode() in run.stderr, lib)
            for mode, path in zip(("off", "on", "vips"), paths, strict=True):
                fields = inspect(path)
                digests = []
                for reader in ("magick", "vips"):
                    reads = [pixels(reader, path, provider) for provider in providers.values()]
                    require(len(set(reads)) == 1 and reads[0][0] == "ok", (name, mode, reader))
                    digests.append(reads[0][2])
                # SDK built against 3.8 lacks AV1E_SET_AUTO_TILES. When the
                # requested mode cannot take effect, compare against off and
                # measure its difference to the 3.12 rendering with tiles on.
                reference = "off" if (name, mode) == ("sdk", "on") else mode
                require(expected.setdefault(reference, digests) == digests, (name, mode, digests))
                raw = subprocess.check_output(["magick", f"{path}[0]", "-depth", "8", "rgba:-"],
                                              env=env, stderr=subprocess.DEVNULL, timeout=90)
                other = first.setdefault(mode, raw)
                require(len(raw) == len(other) == 1024*1024*4, (mode, len(raw)))
                if raw == other:
                    changed = delta = 0
                else:
                    require((name, mode) == ("sdk", "on"), (name, mode))
                    changed = sum(a != b for a, b in zip(raw, other))
                    delta = max(abs(a-b) for a, b in zip(raw, other))
                results.append([name, mode, *fields, *digests, changed, delta])
    with args.output.open("w", newline="") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow("provider mode bytes sha256 mdat_bytes mdat_sha256 cols_log2 rows_log2 base_q_idx magick vips changed_bytes max_delta".split())
        writer.writerows(results)


if __name__ == "__main__":
    main()
