#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reconcile P25 native and conditional artifacts with their stored control cases."""
from argparse import ArgumentParser
from collections import Counter
from itertools import product
from pathlib import Path
from shutil import copyfile

from p219_report import ARCHES, DOCS, digest, read, require, unique, write
from p24_report import match


# Never use one platform's results to define the cases expected from the other.
MAIN = {
    "epochs": (128, "codec order first second library"),
    "extents": (48, "codec idat repeats check"),
    "mini": (12, "codec mode full"),
    "public-edit": (357, "codec source path"),
    "tiles": (96, "codec layout alpha x y cap"),
    "xmp": (120, "codec idat case check"),
    "ordered": (576, "codec dynamic threads strict failed_mask limit_tile cancel_poll unload_in_decode"),
    "local": (56, "codec dynamic threads case rotated"),
    "association": (192, "codec flags strict chroma first_or_serial"),
    "centers": (192, "compression left top order turn axis"),
    "player": (32, "input_ctts cra clock split"),
    "timebase": (144, "timescale first step lossless frame plane"),
}
PROVISIONAL = {
    "headers": (126, "link experimental symbol"),
    "pyramid": (80, "link codec mode unified writer"),
    "camera": (64, "link codec case writer reader"),
    "disabled": (12, "line provider pixels"),
    "build": (129, "profile module name"),
    "defaults": (56, "module name"),
    "parameters": (324, "line"),
}
CONDITIONAL = {"phase": (384, "format width height x y discard")}
PANELS = {**MAIN, **PROVISIONAL, **CONDITIONAL}


def catalogue(name, rows):
    count, fields = PANELS[name]
    unique(rows, count, fields)
    return {tuple(r[f] for f in fields.split()): r for r in rows}


def changes(name, first, second):
    require(first.keys() == second.keys(), (name, first.keys() ^ second.keys()))
    for key in sorted(first):
        a, b = first[key], second[key]
        require(a.keys() == b.keys(), (name, key, a.keys() ^ b.keys()))
        for field in sorted(a):
            if a[field] != b[field]:
                yield key, field, a[field], b[field]


# Pin both native toolchains. A matching encoder transcript by itself does
# not permit arbitrary changes to the version, return code or default value.
# Each profile must be present in full, including the read after a failed set.
AOM_382 = {
    "7": "x265,x265 HEVC encoder (3.5+1-f0c1022b6),1,1,1,1",
    "126": "aom,AOMedia Project AV1 Encoder v3.8.2,1,1,1,1",
    "131": "threads,2,1,1,4,1,64",
    "132": "threads,0/0,4,0/0,4,5/2005,-1,52",
    "220": "5/2006",
    "221": "tune,ssim",
    "223": "tune,0/0,ssim,5/2005,-1,5/2005,-1,115",
}


def check_profile(name, baseline, rows, host):
    delta = {(key, field): b for key, field, _, b in changes(name, baseline, rows)}
    if not delta:
        return
    if name == "parameters":
        expected = {((k,), "values"): v for k, v in AOM_382.items()}
    elif name == "build":
        expected = {((mode, "heifio/CMakeLists.txt", "WITH_GEOTIFF"), field): "OFF"
                    for mode, field in product(("default", "loader-on"), ("rust", "libheif"))}
    else:
        expected = {}
    if delta != expected:
        key = next(k for k in sorted(delta.keys() | expected.keys()) if delta.get(k) != expected.get(k))
        raise ValueError(f"{name}/{host}: unexpected difference at {key} "
                         f"({delta.get(key)!r} vs {expected.get(key)!r})")


def sources(root, local, arch):
    directories = [
        (root / f"reports-{arch}/p25", MAIN),
        (root / f"provisional-{arch}", PROVISIONAL),
    ]
    if local is not None:
        directories.append((root / "conditional-aarch64/p24" if arch == "aarch64" else local, CONDITIONAL))
    for directory, panels in directories:
        names = {p.stem[4:] for p in directory.glob("p25-*.csv")}
        require(names == set(panels), f"{directory.name}: missing or extra tables {names ^ panels.keys()}")
        for name in panels:
            yield name, directory / f"p25-{name}.csv"


def pair(root, local, out, pins=DOCS / "p25"):
    out.mkdir(parents=True, exist_ok=True)
    paths = {a: dict(sources(root, local, a)) for a in ARCHES}
    summary = []
    groups = PANELS if local is not None else {**MAIN, **PROVISIONAL}
    for name, (count, _) in groups.items():
        tables = {a: catalogue(name, read(paths[a][name])) for a in ARCHES}
        control = pins / f"p25-{name}.csv"
        baseline = catalogue(name, read(control))
        stats = {"panel": name, "rows_per_host": count}
        for arch in ARCHES:
            path = paths[arch][name]
            row = tables[arch]
            check_profile(name, baseline, row, arch)
            different = {key for key, _, _, _ in changes(name, baseline, row)}
            stats[arch + "_vs_local"] = len(different)
            stats[arch + "_sha256"] = digest(path)
            if different or digest(control) != digest(path):
                copyfile(path, out / f"p25-{name}-{arch}.csv")
        match(name, *tables.values(), "native platforms")
        stats["identical_rows"] = count
        summary.append(stats)
    write(out, "p25-pair" if local is not None else "p25-native", summary)
    return summary


ROUTES = {"422": (72, 9240, 48), "444": (72, 13536, 0),
          "up": (12, 2256, 0), "rgb": (12, 2256, 0), "back": (12, 2256, 0)}
METRICS = ("compat", "fused", "exact", "compat_exact", "rational")


def precision_rows(rows, arch, native, sharp):
    unique(rows, 180, "width height pattern bits route plane")
    source = (arch, str(native), str(sharp))
    for r in rows:
        require((r["arch"], r["native"], r["sharp"]) == source, f"{source} wrong colour build")
        coded = r["route"] in {"422", "444"}
        samples, unwritten = int(r["samples"]), int(r["unwritten"])
        missing = int(r["route"] == "422" and r["plane"] != "Y")
        w, h = int(r["width"]), int(r["height"])
        require(samples == ((w+1)//2 if missing else w)*h and
                unwritten == missing, f"wrong sample count {source} {r}")
        require(r["outside_float_models"] == ("0" if coded else ""), "unexplained matrix value")
        for metric in METRICS:
            value, peak = r[metric + "_delta"], r[metric + "_max"]
            if not coded and metric not in {"compat", "fused"}:
                require(value == peak == "", f"unexpected direct-path comparison {source}")
                continue
            bound = samples - (unwritten if metric in {"compat", "exact", "fused"} else 0)
            require(0 <= int(value) <= bound and (int(value) > 0) == (int(peak) > 0)
                    and 0 <= int(peak) <= 1, f"invalid colour counts {r}")
        if coded:
            require(r["rational_delta"] == "0", f"disagreement with exact rational oracle {r}")
        selected = "fused" if arch == "aarch64" and native else "compat"
        require(r[selected + "_delta"] == "0", f"unexpected rounding difference {r}")
        if r["route"] in {"up", "rgb"}:
            require(r["compat_delta"] == r["fused_delta"] == "0", f"unexpected early difference {r}")
    for route, (amount, samples, missing) in ROUTES.items():
        data = [r for r in rows if r["route"] == route]
        require(len(data) == amount and sum(int(r["samples"]) for r in data) == samples and
                sum(int(r["unwritten"]) for r in data) == missing, (source, route))
        summary = dict(arch=arch, native=native, sharp=sharp, route=route,
                       planes=amount, samples=samples, written=samples-missing, unwritten=missing)
        for metric in METRICS:
            diff, peak = metric + "_delta", metric + "_max"
            summary[diff] = sum(int(r[diff]) for r in data) if data[0][diff] else ""
            summary[peak] = max(int(r[peak]) for r in data) if data[0][peak] else ""
        yield summary


ORDERS = ("separate", "blue", "red", "red_blue", "green", "green_blue")


def order_rows(rows, arch, native, sharp):
    unique(rows, 18, "matrix bits plane")
    source = (arch, str(native), str(sharp))
    require({(r["matrix"], r["bits"], r["plane"]) for r in rows} ==
            set(product(("1", "6"), ("8", "10", "12"), ("Y", "Cb", "Cr"))), source)
    for r in rows:
        require((r["arch"], r["native"], r["sharp"]) == source, f"wrong FMA build {source}")
        samples = int(r["samples"])
        require(samples == 257 * 33 and all(0 <= int(r[field]) <= samples
                for field in (*ORDERS, "paths_delta")), r)
        require(int(r["paths_max"]) == int(int(r["paths_delta"]) > 0), r)
        yes, no = ("red_blue", "separate") if arch == "aarch64" and native else ("separate", "red_blue")
        require(r[yes] == "0" and r[no] == r["paths_delta"], r)
    counts = {field: sum(int(r[field]) for r in rows) for field in (*ORDERS, "paths_delta")}
    require(counts["paths_delta"] > 0 and sum(counts[k] == 0 for k in ORDERS) == 1,
            "control did not uniquely identify contraction order")
    return dict(arch=arch, native=native, sharp=sharp, samples=samples*len(rows), **counts)


def precision(root, out):
    reports, summary, orders, totals = [], [], [], []
    for (arch, runner), native, sharp in product(
            [("aarch64", "ubuntu-24.04-arm"), ("x86_64", "ubuntu-24.04")], (0, 1), (0, 1)):
        mode, flag = ("native" if native else "separate"), ("ON" if sharp else "OFF")
        path = root / f"color-{runner}-{flag}-{mode}/p20/p25-precision.csv"
        data = read(path.with_name("p25-order.csv"))
        totals.append(order_rows(data, arch, native, sharp))
        orders.extend(data)
        rows = read(path)
        reports.extend(rows)
        summary.extend(precision_rows(rows, arch, native, sharp))
    write(out, "p25-order", orders)
    write(out, "p25-order-summary", totals)
    write(out, "p25-precision", reports)
    write(out, "p25-precision-summary", summary)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, help="extracted artifacts, one folder per name")
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--x86", type=Path, help="local x86-64 optional decoder results")
    scope.add_argument("--native-only", action="store_true", help="only the two native and two provisional jobs")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = pair(args.reports, args.x86, args.output)
    print(len(result), "P25 groups,", sum(r["rows_per_host"] for r in result), "rows per host")
    if not args.native_only:
        precision(args.reports, args.output)
        print("8 colour builds checked")
