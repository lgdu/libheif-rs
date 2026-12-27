#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Audit experimental exports separately from the stable libheif ABI."""
import argparse
import csv
import os
from pathlib import Path
import re
import subprocess
import tempfile

from compare import require

ROOT = Path(__file__).resolve().parents[2]


def exports(lib):
    listing = subprocess.check_output(["nm", "-D", "--defined-only", lib], text=True)
    return {line.split()[-1].split("@")[0] for line in listing.splitlines() if line.strip()}


def panel(args, work):
    with (ROOT / "docs/compatibility/api.csv").open() as src:
        names = [row[2] for row in csv.reader(src) if row[0] in {"实验函数", "扩展声明"}]
    require(len(names) == len(set(names)) == 21, "revisit the 1.23.7 declaration list")
    providers = [args.prefix / "lib/libheif.so.1", args.experimental / "lib/libheif.so.1", args.rust]
    libraries = [exports(lib) for lib in providers]
    rows = [[name, *("export" if name in lib else "absent" for lib in libraries)] for name in names]
    require([len(set(names) & lib) for lib in libraries] == [0, 4, 0], "recheck experimental ABI")
    programs = []
    for name, prefix, flags in (("writer", args.experimental, ["-DPRODUCER", "-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1"]),
                                ("reader", args.prefix, [])):
        exe = work / name
        subprocess.run([os.getenv("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
                        *flags, f"-I{prefix}/include", Path(__file__).with_suffix(".cc"),
                        f"-L{prefix}/lib", "-lheif", "-o", exe], check=True)
        programs.append(exe)

    def run(exe, lib, kind):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{lib.parent}:" + os.getenv("LD_LIBRARY_PATH", ""),
                   LD_BIND_NOW="1", LIBHEIF_PLUGIN_PATH=str(work / "empty"))
        found = re.search(r"libheif.so.1 => (\S+)", subprocess.check_output(["ldd", exe], env=env, text=True))
        require(found and lib.samefile(found.group(1)), "wrong provider")
        proc = subprocess.run([exe, kind, kind + ".avif"], cwd=work, env=env, capture_output=True,
                              text=True, timeout=30)
        if proc.returncode == 2 and exe == programs[1]:
            return proc.stderr.strip().split(" ", 1)[0]
        require(proc.returncode == 0, (kind, proc.stderr, proc.returncode))
        return " | ".join(proc.stdout.splitlines())

    (work / "empty").mkdir()
    for kind in ("pymd", "tili"):
        run(programs[0], providers[1], kind)
        observations = [run(programs[1], lib, kind) for lib in providers]
        if kind == "pymd":
            require(observations[1] == observations[2] and observations[1].count("layer ") == 2,
                    (kind, observations))
        else:
            require(observations[1].count("tile ") == 2 and observations[1] == observations[2],
                    ("revisit experimental tiled support", observations))
        rows.append([kind + " read", *observations])
    with args.output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow("probe upstream_stable upstream_experimental rust".split())
        writer.writerows(rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("prefix", "experimental", "rust", "output"):
        parser.add_argument("--" + field, type=lambda p: Path(p).absolute(), required=True)
    with tempfile.TemporaryDirectory() as directory:
        panel(parser.parse_args(), Path(directory))
