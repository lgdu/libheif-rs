#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check dynamic visibility and archive linkability independently of Rust features."""
from collections import Counter
import csv
from hashlib import sha256
from itertools import product
from math import isclose, sqrt
import os
from pathlib import Path
import shlex
import subprocess as sp
import sys

from records import save

HERE = Path(__file__).resolve().parent
DOCS = HERE.parents[2] / "docs"
SIDES = ("libheif", "rust")
KINDS = ("shared", "public", "static")


def check(ok, *detail):
    if not ok:
        raise ValueError(detail)


def load(name):
    with (DOCS / f"c-abi-{name}.csv").open(newline="") as stream:
        return {r["name"]: r for r in csv.DictReader(stream)}


def symbols(path, static, names):
    fields = "--syms" if static else "--dyn-syms"
    got = {}
    with sp.Popen(["readelf", "-W", fields, path], stdout=sp.PIPE, text=True) as tool:
        for line in tool.stdout:
            if "heif_" not in line:
                continue
            f = line.split()
            if len(f) < 8 or f[4] not in ("GLOBAL", "WEAK") or f[6] == "UND":
                continue
            name = f[7].split("@")[0]
            if name in names:
                got[name] = f[3] + (":" + f[2] if f[3] == "OBJECT" else "")
    check(not tool.returncode, path)
    return got


def paths(prefix, root, extra, kind, enabled):
    slug = ("ON" if kind != "public" else "OFF") + ("-ON" if enabled else "-OFF")
    rs = root / f"rust-{slug}/inst/lib"
    if kind == "static":
        up = root / ("static" if enabled else "plain") / "libheif"
    elif kind == "public":
        up = root / ("experimental" if enabled else "public") / "libheif"
    else:
        up = extra if enabled else prefix / "lib"
    return [up, rs]


def inventory(prefix, root, extra):
    stable = load("symbols")
    other = load("excluded")
    check((len(stable), len(other)) == (466, 21))
    for enabled, kind in product((0, 1), KINDS):
        dirs = paths(prefix, root, extra, kind, enabled)
        static = kind == "static"
        filename = "libheif.a" if static else "libheif.so.1"
        check((dirs[1].parent / "include/libheif/heif_experimental.h").exists() == bool(enabled))
        tables = [symbols(d / filename, static, stable.keys() | other.keys()) for d in dirs]
        for t in tables:
            check(stable.keys() <= t.keys(), enabled, kind, stable.keys() - t.keys())
        for name, item in sorted(other.items()):
            plugin = item["module"] == "plugin"
            public = item["kind"] == "experimental"
            expected = (plugin or enabled) and (public or kind != "shared")
            want = ("OBJECT:16" if plugin else "FUNC") if expected else "-"
            values = [table.get(name, "-") for table in tables]
            check(values == [want, want], kind, enabled, name, values, want)
            yield kind, enabled, name, 466, *values


def build(source, prefix, root, extra, kind, enabled, program):
    up, rs = paths(prefix, root, extra, kind, enabled)
    cpp = program.suffix == ".cc"
    obj = root / f"{program.stem}-{enabled}.o"
    abi = ["-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1"] if enabled else []
    cmd = (["c++", "-std=c++17"] if cpp else ["cc", "-std=c11"])
    sp.run([*cmd, "-Wall", "-Wextra", "-Werror", "-O2", "-fPIC", *abi,
            "-I", source / "libheif/api", "-I", prefix / "include", "-c", program, "-o", obj], check=True)
    clients = []
    for side, directory in zip(SIDES, (up, rs)):
        static = kind == "static"
        app = root / f"{program.stem}-{kind}-{enabled}-{side if static else 'both'}"
        env = dict(os.environ, LD_LIBRARY_PATH=f"{directory}:{os.environ['LD_LIBRARY_PATH']}",
                   PKG_CONFIG_PATH=f"{rs}/pkgconfig:{os.environ.get('PKG_CONFIG_PATH', '')}")
        env.pop("LD_PRELOAD", None)
        if static:
            if side == "libheif":
                args = [up / "libheif.a", "-lde265", "-lx265", "-ldav1d", "-laom", "-ldl", "-pthread"]
            else:
                args = shlex.split(sp.check_output(
                    ["pkg-config", "--libs", "libheif-static"], env=env, text=True))
            sp.run(["c++", obj, *args, "-o", app], env=env, check=True)
        elif side == "libheif":
            # Link once to the original, substitute the Rust shared object at run time.
            sp.run(["c++", obj, up / "libheif.so.1", "-Wl,-rpath-link," + env["LD_LIBRARY_PATH"],
                    "-o", app], env=env, check=True)
        linked = sp.check_output(["ldd", app], env=env, text=True)
        libs = [line.split()[2] for line in linked.splitlines() if "libheif.so" in line]
        check("not found" not in linked and (not libs if static else len(libs) == 1 and
              (directory / "libheif.so.1").samefile(libs[0])), app, linked)

        def invoke(*args, app=app, env=env):
            return sp.check_output([app, *map(str, args)], env=env, cwd=root, timeout=60)

        clients.append(invoke)
    return clients


def close(a, b):
    return all(isclose(x, y, abs_tol=1e-12, rel_tol=1e-13) for x, y in zip(a, b, strict=True))


def intrinsics(i, fixed):
    # heif_experimental.cc scales vertical focal length by width on
    # input and height on output, unless the two axes are linked.
    fx, fy, x, y, skew = [(160, 160, 64, 48, 0), (160, 192, 54, -9, .5),
                           (160, 160, -31, 64, 0), (177.123, 89.71, 30.21, 51.12, -.073)][i]
    def quant(v, n=30):
        return int(v * (1 << n)) / (1 << n) if fixed else v
    return [128*quant(fx/128), (128 if fx == fy else 96)*quant(fy/128),
            128*quant(x/128), 96*quant(y/96), quant(skew, 31)]


def camera(clients, root, kind):
    objects = b"0/0,5/2005,5/2006"
    for c in clients:
        check(c().strip() == objects)
    x, y, z = 1/8, -1/4, 1/4
    w = sqrt(1-x*x-y*y-z*z)
    pose = [21, -5, -13, 5,
            1-2*(y*y+z*z), 2*(x*y-w*z), 2*(x*z+w*y),
            2*(x*y+w*z), 1-2*(x*x+z*z), 2*(y*z-w*x),
            2*(x*z-w*y), 2*(y*z+w*x), 1-2*(x*x+y*y)]
    for i, codec, (side, writer) in product(range(4), ("heic", "avif"), zip(SIDES, clients)):
        path = root / f"camera-{side}-{i}.{codec}"
        status, initial = writer(path, int(codec == "avif"), i).splitlines()
        check(status == objects and close(map(float, initial.split(b",")), intrinsics(i, False)), i, initial)
        for target, reader in zip(SIDES, clients):
            status, a, b, p, q = reader(path).splitlines()
            check(a == b and p == q and status == objects, path)
            result = [float(x) for x in a.split(b",")]
            check(close(result, intrinsics(i, True)), path, i, result)
            check(close(map(float, p.split(b",")), pose), path, i, p)
            yield kind, codec, i, side, target, *result, "exact", "exact", "exact"


def image(mode):
    raw = bytearray()
    for i in range(3):
        grid = mode and (i or mode >= 3)
        w, h = 96 << i, 64 << i
        for channel, s in enumerate([1, 2, 2]):
            tw, th = ((64 if i else 96)//s, 64//s) if grid else (w//s, h//s)
            for y in range(h//s):
                for x in range(w//s):
                    seed = i*25 + (y//th)*(w//s//tw) + x//tw if grid else i
                    raw.append((x%tw*7 + y%th*11 + seed*13 + channel*73) % 256)
    return bytes(raw)


def pyramid(clients, root, kind):
    data = [image(i) for i in range(5)]
    for codec, mode, unified, (side, writer) in product(("heic", "avif"), range(5), (0, 1), zip(SIDES, clients)):
        path = root / f"pyramid-{kind}-{side}-{mode}-{unified}.{codec}"
        status, *numbers = writer(path, int(codec == "avif"), mode, unified).decode().strip().split(",")
        fields = list(map(int, numbers))
        row = [kind, codec, mode, unified, side]
        if status == "pending":
            check(side == "libheif" and mode in (1, 3), row, fields)
            check(fields == ([1,0,0,0,0,192,128,2,3] if mode == 1 else [0,0,0,0,0,96,64,1,1]), row, fields)
            yield *row, "zero-before-save", " ".join(numbers), "", "", ""
            continue
        check(status == "written" and len(fields) == 4, row, fields)
        group, low, middle, high = fields
        check(low < middle < high and (group > high if unified else group == 1), row, fields)
        info = [(low,4,1,1), (middle,2,2,3), (high,1,4,6)]
        if not mode:
            info = [(idx, n, 1, 1) for idx, n, _, _ in info]
        text = "".join("%d,%d,%d,%d\n" % part for part in info).encode()
        for reader in clients:
            pixels = reader(path, group)
            check(pixels == data[mode] + text, row, len(pixels), pixels[-len(text):], text)
        yield *row, status, " ".join(numbers), 3, len(data[mode]), sha256(data[mode]).hexdigest()


def main():
    args = tuple(Path(p).resolve() for p in sys.argv[1:])
    _, prefix, root, extra = args
    save("headers", "link experimental symbol stable upstream rust", inventory(prefix, root, extra))
    cases, layers = [], []
    for kind in ("public", "static"):
        for c in build(*args, kind, False, HERE / "headers.c"):
            check(c() == b"0/0,5/2005,5/2006\n", kind)
        cases.extend(camera(build(*args, kind, True, HERE / "headers.c"), root, kind))
        layers.extend(pyramid(build(*args, kind, True, HERE / "pyramid.cc"), root, kind))
    save("camera", "link codec case writer reader fx fy cx cy skew rotation position world", cases)
    save("pyramid", "link codec mode unified writer result ids_or_dimensions layers bytes sha256", layers)
    print("pyramid", Counter(r[5] for r in layers))


if __name__ == "__main__":
    main()
