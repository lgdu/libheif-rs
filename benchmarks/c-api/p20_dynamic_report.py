#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute dynamic-client panels. Keep the P13 control and release SDK separate."""
import argparse
from hashlib import file_digest, sha256
import json
from pathlib import Path
import platform
import re
from statistics import median
import tarfile
from tempfile import TemporaryDirectory

from p20_dynamic import (
    DETAILS, ENGINES, FIELDS, STAGES, TAGS, TRIALS,
    account, read, require, summarize, verify_rgb, write,
)
from p20_residency import KEY, check_stages
from release_report import ARCHES
from release_rgb import SDK_SHA256

FULL = ("arch codec source path width height cpus rgb_sha256 original_median_ns "
        "original_peak_kib rust_median_ns rust_peak_kib").split()
DIGESTS = {*ENGINES, "libde265", "dav1d", "resident", "full"} | {
    fmt+"_"+part for fmt in TAGS for part in (*ENGINES, "client", "meter")
}


def check_times(idx, row, data):
    """Count and order AB/BA trials and repeat clock subtraction before taking medians."""
    fmt, cpus = row["codec"], int(row["cpus"])
    require(len(data) == TRIALS*2, "incomplete timing panel")
    fields = FIELDS + DETAILS[fmt]
    checked = []
    for step, values in enumerate(data):
        rnd, pos = divmod(step, 2)
        engine = ENGINES[(idx + rnd + pos) % 2]
        require(all(values[k] == row[k] for k in KEY)
                and values["trial"] == str(rnd+1) and values["engine"] == engine,
                "unexpected pair")
        require({k for k, v in values.items() if v != ""} ==
                {*KEY, *fields, "trial", "engine", "clock", "self_ns"}, "unexpected timing fields")
        raw = {k: int(values[k]) for k in fields}
        derived = account(raw, fmt, cpus)
        require(all(str(v) == values[k] for k, v in derived.items()), "changed clock")
        checked.append(dict(trial=rnd+1, engine=engine, **raw, **derived))
    return {k: str(v) for k, v in summarize(row, checked).items()}


def check_full_times(row, data):
    """Rebuild uninstrumented wall medians and worst peaks from complete pairs."""
    require(len(data) == TRIALS * 2, "incomplete full-process measurements")
    measured = {engine: [] for engine in ENGINES}
    for step, values in enumerate(data):
        rnd, pos = divmod(step, 2)
        engine = ENGINES[(rnd + pos) % 2]
        ns, peak = int(values["ns"]), int(values["peak_kib"])
        require(values.keys() == {*KEY, "trial", "engine", "ns", "peak_kib"}
                and all(values[k] == row[k] for k in KEY)
                and values["trial"] == str(rnd+1) and values["engine"] == engine
                and min(ns, peak) > 0, "unexpected full-process pair")
        measured[engine].append((ns, peak))
    for engine, trials in measured.items():
        require(median(t for t, _ in trials) == float(row[engine+"_median_ns"])
                and max(k for _, k in trials) == int(row[engine+"_peak_kib"]),
                "changed full-process summary")


def check_builds(arch, builds, sdk_revision=None, *, plain_c=False):
    digests = DIGESTS
    fields = {"arch"}
    if plain_c:
        require(sdk_revision is not None, "C11 control requires the Linux SDK")
        digests = digests | {"c11_client"}
    if sdk_revision is not None:
        fields.add("sdk_revision")
        digests = digests | {"libde265_rs", "archive", "full_trials"}
        require(builds.get("sdk_revision") == sdk_revision and
                builds.get("libde265_rs") == SDK_SHA256[arch] != builds.get("libde265"),
                "wrong SDK revision or decoder")
    require(builds.keys() == fields | digests and builds["arch"] == arch and
            all(re.fullmatch("[0-9a-f]{64}", builds[k]) for k in digests), "invalid build record")
    require(builds["original"] != builds["rust"] and
            all(builds[f+"_original"] != builds[f+"_rust"] for f in TAGS), "identical providers")


def verify(arch, folder, full, sdk_revision=None, *, images=False, plain_c=False):
    builds = json.loads((folder / "builds.json").read_text())
    check_builds(arch, builds, sdk_revision, plain_c=plain_c)
    require(builds["full"] == sha256(full.read_bytes()).hexdigest(), "wrong full-process table")
    rows = read(full)
    if images:
        from p20_sdk_images import verify_images
        require(sdk_revision is not None, "SDK inputs require the matching SDK")
        verify_images(arch, rows)
    else:
        verify_rgb(arch, rows)
    results, raw, stages = (read(folder / f"c-{name}.csv") for name in ("decode", "trials", "stages"))
    nr = len(ENGINES) * TRIALS
    ns = len(ENGINES) * len(STAGES)
    require(len(rows) == len(results) and len(raw) == nr * len(rows)
            and len(stages) == ns * len(rows), "unexpected panel sizes")
    for i, row in enumerate(rows):
        check_stages(row, stages[i*ns:(i+1)*ns])
        require(check_times(i, row, raw[i*nr:(i+1)*nr]) == results[i], "changed summary")
    panel = {"builds": [builds], "decode": results, "trials": raw, "stages": stages}
    if sdk_revision is not None:
        source = folder / "c-full-trials.csv"
        require(builds["full_trials"] == sha256(source.read_bytes()).hexdigest(),
                "wrong full-process trials")
        full_data = read(source)
        require(len(full_data) == len(rows)*nr, "unexpected full-process sample count")
        for i, row in enumerate(rows):
            check_full_times(row, full_data[i*nr:(i+1)*nr])
        panel["full-trials"] = full_data
    return panel


def collect(root, output, revision, sdk=False, *, images=False, plain_c=False):
    require(re.fullmatch("[0-9a-f]{40}", revision), "expected the full project revision")
    if sdk:
        panels = []
        for arch in ARCHES:
            if plain_c:
                folder = root / ("sdk-c11-" + arch) / ("images" if images else "small")
            else:
                folder = root / (("sdk-images-" if images else "sdk-client-") + arch)
            panels.append(verify(arch, folder, folder/"c-rgb8.csv", revision,
                                 images=images, plain_c=plain_c))
    else:
        panels = [verify(arch, root/("dynamic-"+arch), root/("reports-"+arch)/"c-rgb8.csv")
                  for arch in ARCHES]
    output.mkdir(exist_ok=True, parents=True)
    for table in panels[0]:
        rows = [row for panel in panels for row in panel[table]]
        if table == "builds":
            rows = [dict(revision=revision, **r) for r in rows]
        prefix = "sdk-c11" if plain_c else "sdk" if sdk else "c"
        if images:
            prefix += "-images"
        write(output/f"{prefix}-{table}.csv", rows)
    for panel in panels:
        data = panel["decode"]
        counts = [sum(int(r[k+"_ok"]) for r in data) for k in ("self", "memory", "both")]
        print(data[0]["arch"], len(data), "cases, self/RSS/both:", *counts)


def verify_package(path, build, package):
    """Tie the pristine DSO, the timing probe's archive and HEVC runtime to one download."""
    require(build["arch"] == package["arch"] and build["revision"] == package["commit"],
            "unexpected SDK platform or revision")
    with path.open("rb") as data:
        require(file_digest(data, "sha256").hexdigest() == package["sha256"], "changed SDK tarball")
    expected = {"lib/libheif.so.1": ("rust", "shared_bytes"),
                "lib/libheif.a": ("archive", "static_bytes"),
                "libde265-rs/lib/libde265.so.0": ("libde265_rs", None)}
    pending = set(expected)
    prefix = path.name.removesuffix(".tar.gz") + "/"
    commit = None
    with tarfile.open(path, "r:gz") as tar:
        for member in tar:
            if member.name == prefix + "COMMIT":
                require(commit is None and member.isfile() and member.size == 41, "invalid commit file")
                commit = tar.extractfile(member).read().decode("ascii").strip()
            elif member.name.startswith(prefix) and member.name[len(prefix):] in expected:
                name = member.name[len(prefix):]
                require(name in pending, f"duplicate SDK member {name}")
                pending.remove(name)
                key, size = expected[name]
                require(member.isfile() and (not size or member.size == int(package[size])),
                        f"unexpected SDK member {name}")
                stream = tar.extractfile(member)
                require(file_digest(stream, "sha256").hexdigest() == build[key],
                        f"SDK binary differs from measurement: {name}")
    require(not pending and commit == build["revision"], "incomplete or wrong SDK archive")


def verify_snapshot(root, prefix):
    """Reconstruct the workflow inputs and recheck every archived AB/BA pair."""
    require(prefix in ("c", "sdk", "sdk-images", "sdk-c11", "sdk-c11-images"), "unexpected client panel")
    sdk = prefix != "c"
    names = ["decode", "stages", "trials"]
    if sdk:
        names.append("full-trials")
    data = {name: read(root/f"{prefix}-{name}.csv") for name in names}
    builds = read(root/f"{prefix}-builds.csv")
    revision, = {r["revision"] for r in builds}
    require(re.fullmatch("[0-9a-f]{40}", revision) and
            [r["arch"] for r in builds] == list(ARCHES), "unexpected archived builds")
    require(all({r["arch"] for r in rows} == set(ARCHES) for rows in data.values()),
            "unexpected archived platforms")
    for record in builds:
        arch = record["arch"]
        build = {k: v for k, v in record.items() if k != "revision"}
        with TemporaryDirectory() as directory:
            work = Path(directory)
            (work/"builds.json").write_text(json.dumps(build))
            for name, rows in data.items():
                write(work/f"c-{name}.csv", [r for r in rows if r["arch"] == arch])
            full = work/"c-rgb8.csv"
            write(full, [{key: r[key] for key in FULL}
                         for r in data["decode"] if r["arch"] == arch])
            verify(arch, work, full, revision if sdk else None,
                   images=prefix.endswith("-images"), plain_c=prefix.startswith("sdk-c11"))
    return builds


def compare_hosts(cxx, c11):
    """A new harness commit is OK only when all measured providers match."""
    fields = ("arch", "rust", "archive", "original", "libde265", "libde265_rs", "dav1d")
    for a, b in zip(cxx, c11, strict=True):
        require(all(a[k] == b[k] for k in fields), "C and C++ loaded different libraries")
        require("c11_client" in b and "c11_client" not in a and
                all(a[k] != b[k] for k in ("resident", "HEIC_client", "AVIF_client")),
                "C and C++ clients not distinct")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory with extracted artifacts")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sdk", action="store_true", help="combine sdk-client-ARCH directories")
    mode.add_argument("--check-sdk", action="store_true", help="check a single native SDK report")
    mode.add_argument("--snapshot", action="store_true", help="recheck the aggregated panels")
    parser.add_argument("--images", action="store_true", help="use the public P20 RGB8 image set")
    parser.add_argument("--plain-c", action="store_true", help="verify the separate C11 client")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--packages", type=Path, help="compare the snapshot to both Linux SDK tarballs")
    parser.add_argument("--revision", help="full commit ID of the workflow run")
    args = parser.parse_args()
    if (args.images or args.plain_c) and not (args.sdk or args.check_sdk):
        parser.error("--images and --plain-c need --sdk or --check-sdk")
    if args.packages and not args.snapshot:
        parser.error("--packages needs --snapshot")
    if args.snapshot:
        if args.revision or args.output:
            parser.error("--snapshot reads the archived revisions and writes no files")
        packages = read(args.root.parent/"distribution/linux.csv") if args.packages else []
        c11 = any(args.root.glob("sdk-c11-*.csv"))
        for prefix in ("c", "sdk", "sdk-images"):
            records = verify_snapshot(args.root, prefix)
            if c11 and prefix != "c":
                label = prefix.replace("sdk", "sdk-c11")
                other = verify_snapshot(args.root, label)
                compare_hosts(records, other)
                print(label, other[0]["revision"], "OK")
            if args.packages and prefix != "c":
                for row in records:
                    arch = row["arch"]
                    package, = (p for p in packages if p["arch"] == arch)
                    path, = args.packages.glob(f"libheif-rs-*-linux-{arch}-gnu-sdk.tar.gz")
                    verify_package(path, row, package)
            print(prefix, records[0]["revision"], "OK")
    elif args.revision is None:
        parser.error("--revision is required to verify workflow artifacts")
    elif args.check_sdk:
        require(re.fullmatch("[0-9a-f]{40}", args.revision), "expected full revision")
        verify(platform.machine(), args.root, args.root/"c-rgb8.csv", args.revision,
               images=args.images, plain_c=args.plain_c)
    else:
        if not args.output:
            parser.error("--output is required to collect reports")
        collect(args.root, args.output, args.revision, args.sdk, images=args.images, plain_c=args.plain_c)
