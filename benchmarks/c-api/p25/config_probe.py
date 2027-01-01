#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare cache entries, initialized ABI fields and live encoder descriptors.

The cache is evidence of configuration, not a proxy for successful builds.
The presets, modules, installed clients and parameter effects have their own tests.
"""
import csv
import io
import json
import os
from pathlib import Path
import subprocess as sp
import sys

from records import save

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[2]
BASELINE = PROJECT / "docs/p25/config-baseline.csv"


def require(ok, *why):
    if not ok:
        raise ValueError(why)


def cache(src, build, upstream, plugins):
    args = ["cmake", "-S", src, "-B", build, "-DCMAKE_INSTALL_LIBDIR=lib",
            "-DCMAKE_INSTALL_PREFIX=/opt/heif-p25"]
    if src == PROJECT:
        args.append(f"-DLIBHEIF_SOURCE={upstream}")
    if plugins:
        args.append("-DENABLE_PLUGIN_LOADING=ON")
    run = sp.run(args, stdout=sp.PIPE, stderr=sp.STDOUT, text=True)
    if run.returncode:
        raise RuntimeError(run.stdout[-5000:])
    entries = {}
    for line in (build / "CMakeCache.txt").read_text().splitlines():
        if not line or line.startswith(("#", "//")) or "=" not in line:
            continue
        name, value = line.split("=", 1)
        key, kind = name.split(":", 1)
        if kind in ("BOOL", "STRING", "PATH", "FILEPATH"):
            entries[key] = value or "(empty)"
    return entries


def presets(src):
    result = {}
    for profile in json.loads((src / "CMakePresets.json").read_text())["configurePresets"]:
        parent = result.get(profile.get("inherits"), {})
        result[profile["name"]] = dict(parent, **profile["cacheVariables"])
    return result


def configure(upstream, root):
    with BASELINE.open(newline="") as fp:
        keys = [(row["module"], row["name"]) for row in csv.DictReader(fp)
                if row["module"].endswith("CMakeLists.txt") and row["implementation"] != "未实现"]
    require(len(keys) == len(set(keys)) == 62)
    for plugins in (False, True):
        mode = "loader-on" if plugins else "default"
        a, b = (cache(src, root / f"configure-{mode}-{i}", upstream, plugins)
                for i, src in enumerate((upstream, PROJECT)))
        require(a["ENABLE_PLUGIN_LOADING"] == "ON" and b["ENABLE_PLUGIN_LOADING"] ==
                ("ON" if plugins else "OFF"), mode)
        for group, k in keys:
            # Some entries only exist for Apple, installed TIFF, or optional modules.
            if k.endswith("_PLUGIN") and plugins:
                require(k in a and k in b, group, k)
            if k == "WITH_GEOTIFF":
                require((k in a) == (k in b), group, k)
            yield mode, group, k, a.get(k, "-"), b.get(k, "-")
    a, b = presets(upstream), presets(PROJECT)
    require(a.keys() == b.keys() and len(a) == 5)
    for k in sorted(a):
        common = a[k].keys() & b[k].keys()
        require(common and all(a[k][name] == b[k][name] for name in common), k)
        yield ("preset", "CMakePresets.json", k,
               f"{len(common)}/{len(a[k])}", f"{len(common)}/{len(b[k])}")


def compile_probe(path, prefix, root):
    exe = root / path.stem
    sp.run(["cc", "-std=c11", "-O2", "-fPIC", "-Wall", "-Wextra", "-Werror",
            "-Wno-deprecated-declarations", "-I", prefix / "include", path,
            prefix / "lib/libheif.so.1", "-Wl,-rpath-link," + os.environ["LD_LIBRARY_PATH"],
            "-ldl", "-o", exe], check=True)

    def invoke(lib, *flags):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{lib}:{os.environ['LD_LIBRARY_PATH']}",
                   LIBHEIF_PLUGIN_PATH=str(root / "empty"))
        env.pop("LD_PRELOAD", None)
        data = sp.check_output([exe, lib / "libheif.so.1", *flags], env=env, timeout=30)
        return list(csv.reader(io.StringIO(data.decode())))
    return invoke


def fields(probe, prefix, default, control, uncompressed):
    original, rust, matched = (probe(d) for d in (prefix / "lib", default, control))
    require(len(original) == len(rust) == 55 and original == matched, original, matched)
    delta = [(a, b) for a, b in zip(original, rust) if a != b]
    field = ["heif_color_conversion_options", "preferred_chroma_downsampling_algorithm"]
    require(delta == [([*field, "2"], [*field, "3"])], delta)
    require(original[-1] == ["mask", "interleave", "planar" + " 5/2005"*8])
    for p, q, r in zip(original, rust, matched):
        yield *p, q[2], r[2]
    # The upstream base build doesn't include the uncompressed encoder.
    storage = [probe(d, "storage")[-1] for d in (uncompressed, default, control)]
    require(storage == [["uncompressed", *original[-1][1:]]]*3, storage)
    yield *storage[0], storage[1][2], storage[2][2]


def encoders(probe, prefix, default):
    a, b = probe(prefix / "lib"), probe(default)
    require(len(a) == 324 and a == b, len(a), [(x, y) for x, y in zip(a, b) if x != y][:5])
    name = "-"
    for i, row in enumerate(a, 1):
        if row[0] == "encoder":
            name = row[1]
        yield i, name, row[0], ",".join(row[1:]), "equal"


def main(upstream, prefix, root, default, control, uncompressed):
    save("build", "profile module name libheif rust", configure(upstream, root))
    save("defaults", "module name libheif rust rust_without_sharp",
         fields(compile_probe(HERE / "defaults.c", prefix, root),
                prefix, default, control, uncompressed))
    save("parameters", "line encoder operation values comparison",
         encoders(compile_probe(HERE.parent / "encoders.c", prefix, root), prefix, default))


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
