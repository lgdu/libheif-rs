#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Join independent P24 evidence. No runners, credentials or original images are needed."""
from argparse import ArgumentParser
from collections import Counter
from itertools import product
from pathlib import Path
from shutil import copyfile

from p219_report import ARCHES, DOCS, digest, read, require, unique, write
import p22_report as p22
import p23_report as p23
import p24_report as p24
from p24_report import match

DESKTOP = ("linux-aarch64", "linux-x86_64", "macos-arm64", "windows-gnu", "windows-msvc")
SHARED = {
    "fields": (34, "file storage entry"),
    "lossless-svt4": (224, "encoder mask format alpha switches"),
    "lossless-alt": (224, "encoder mask format alpha switches"),
    "reversible": (72, "encoder format x y"),
    "vvc-depth": (4, "encoder kind chroma bits"),
    "vvc-framing": (20, "kind prefix_or_case decoder"),
    "vvc-switch": (4, "decoder middle_encoder middle_width middle_depth"),
}


def keyed(file, count, key):
    rows = read(file)
    unique(rows, count, key)
    return {tuple(row[k] for k in key.split()): row for row in rows}


def desktop(paths, out):
    """Check the actual call sets, independently of the export counts."""
    summary = []
    control = {}
    for target in DESKTOP:
        directory = paths[target]
        direct = directory / f"p24-direct-{target}.csv"
        sessions = directory / f"p24-sessions-{target}.csv"
        calls = read(direct)
        cases = read(sessions)
        unique(calls, 465, "symbol")
        unique(cases, 118, "index")
        require(all(r["target"] == target for r in calls + cases), f"wrong ABI in {target}")
        require(all(int(r["upstream_calls"]) > 0 and r["upstream_calls"] == r["rust_calls"] for r in calls),
                f"missing paired calls in {target}")
        require(Counter((r["writer"], r["check"]) for r in cases)
                == {(s, c): n for s in ("upstream", "rust") for c, n in (("same", 33), ("write", 26))}, f"missing client comparisons in {target}")
        roster = {r["symbol"]: r["clients"] for r in calls}
        if not control:
            control = roster
        require(roster == control, f"client coverage differs on {target}")
        for file in (direct, sessions):
            if file.resolve() != (out / file.name).resolve():
                copyfile(file, out / file.name)
        summary.append(dict(target=target, functions=len(calls), sessions=len(cases),
                            upstream=sum(int(r["upstream_calls"]) for r in calls),
                            rust=sum(int(r["rust_calls"]) for r in calls),
                            direct_sha256=digest(direct), sessions_sha256=digest(sessions)))
    write(out, "desktop", summary)


def precision(paths, out):
    all_rows = []
    summary = []
    for key in product(ARCHES, ("separate", "native"), ("OFF", "ON")):
        arch, mode, sharp = key
        rows = read(paths[key] / "p24-precision.csv")
        unique(rows, 294, "width height pattern bits route plane")
        expected = (arch, str(int(mode == "native")), str(int(sharp == "ON")))
        require(all((r["arch"], r["native"], r["sharp"]) == expected for r in rows), key)
        total = Counter()
        for route in sorted({r["route"] for r in rows}):
            group = [r for r in rows if r["route"] == route]
            sums = {f: sum(int(r[f]) for r in group) for f in
                    ("checked", "unwritten", "different", "original_model", "rust_model")}
            total.update(sums)
            peaks = {f: max(int(r[f]) for r in group) for f in ("max_delta", "original_max", "rust_max")}
            summary.append(dict(arch=arch, mode=mode, sharp=sharp, route=route, planes=len(group), **sums, **peaks))
        require(total["checked"] == 70944 and total["unwritten"] == 96, f"{key}: missing values")
        expected_diffs = 220 if (arch, mode) == ("aarch64", "native") else 0
        require(total["different"] == expected_diffs, f"{key}: changed rounding")
        all_rows.extend(rows)
    write(out, "p24-precision", all_rows)
    write(out, "precision", summary)


def browser(folder, out):
    table = folder / "p24-browser.csv"
    rows = read(table)
    unique(rows, 72, "engine build sample id")
    require(Counter((r["engine"], r["build"]) for r in rows)
            == dict.fromkeys(product(("chromium", "firefox", "node-wasm"), ("original", "rust", "full")), 8),
            "missing browser")
    require(all(r["version"] == "1.23.7" and r["entries"] == "203" and r["releases"] == "17"
                and r["retained"] == ("-" if r["build"] == "original" else "pass") and r["av1"] == "11/6003"
                for r in rows), "unexpected export, lifetime or codec result")
    images = {}
    for row in rows:
        key = row["sample"], row["id"], "full" if row["build"] == "full" else "compat"
        data = {k: v for k, v in row.items() if k not in ("engine", "build", "retained")}
        require(images.setdefault(key, data) == data, f"pixel, metadata or geometry change: {key}")
    copyfile(table, out / table.name)


def vvc(hosts, replay, out):
    """Separate local encoder differences from decoding the *same* ARM output."""
    sets = {}
    for arch, folder in [*hosts.items(), ("replay", replay)]:
        inputs = folder / "p24-vvc-inputs.csv"
        data = keyed(inputs, 20, "case")
        sets[arch] = data
        table = folder / "p24-vvc.csv"
        samples = keyed(table, 80, "encoder kind chroma depth writer decoder threads")
        for key, row in samples.items():
            name = "-".join(key[:5]) + ".heif"
            require(row["rust"] == "exact" and row["sha256"] == data[name,][row["decoder"]]
                    and row["threads"] in ("1", "3"), f"{arch}: {key} decoder mismatch")
        for file in (table, inputs):
            copyfile(file, out / f"{file.stem}-{arch}.csv")
    comparison = []
    for (name,), arm in sets["aarch64"].items():
        x86 = sets["x86_64"][name,]
        same = sets["replay"][name,]
        require(arm["file_sha256"] == same["file_sha256"] and arm["bytes"] == same["bytes"],
                f"{name}: replayed a different file")
        require(x86["vvdec"] == x86["ffmpeg"] and same["vvdec"] == same["ffmpeg"]
                == arm["no_alias"] == arm["ffmpeg"], f"{name}: unresolved same-stream difference")
        comparison.append(dict(case=name, same_encoding=int(arm["file_sha256"] == x86["file_sha256"]),
                               same_local_ffmpeg=int(arm["ffmpeg"] == x86["ffmpeg"]),
                               same_local_vvdec=int(arm["vvdec"] == x86["vvdec"]),
                               replay_ffmpeg=1, replay_vvdec=int(same["vvdec"] == arm["vvdec"]),
                               replay_no_alias=1))
    write(out, "vvc-replay", comparison)


def conditional(hosts, out):
    for tag, (count, fields) in SHARED.items():
        name = f"p24-{tag}.csv"
        left, right = (keyed(hosts[arch] / name, count, fields) for arch in ARCHES)
        match(name, left, right, "native conditional builds")
        copyfile(hosts["x86_64"] / name, out / name)
    settings = {}
    for arch in ARCHES:
        file = hosts[arch] / "p24-cli-plugins.csv"
        cases = keyed(file, 20, "codec width height quality")
        copyfile(file, out / f"p24-cli-plugins-{arch}.csv")
        for key, row in cases.items():
            common = {k: v for k, v in row.items() if k not in {
                "default_sha256", "passthrough_sha256", "samples_sha256", "control_samples_sha256",
                "different_from_ffmpeg", "ffmpeg_samples_sha256"}}
            require(settings.setdefault(key, common) == common, f"{key}: changed compressed output")
            require(row["successful_reads"] == ("4" if key[0] == "jpeg" and key[3] == "20" else "8"), key)
            if key[0] == "htj2k":
                require(row["samples_sha256"] == row["control_samples_sha256"] != "-", f"{key}: OpenJPEG drift")
            if key[0] == "vvc":
                control = "control_samples_sha256" if arch == "aarch64" else "samples_sha256"
                require(row[control] == row["ffmpeg_samples_sha256"] != "-", f"{key}: VVdeC control changed")
    return len(settings)


def platform_changes(paths, out):
    """Retain the original field values alongside the phase-specific checks.

    Exclude only the host labels checked in the two normalizers. In particular,
    preserve per-architecture reference pixels, schedules and floating point data.
    """
    changes = []
    panels = []
    for phase, source in (("p22", p22), ("p23", p23), ("p24", p24)):
        for panel, (count, fields) in source.PANELS.items():
            keys = fields.split()
            tables = {}
            normalized = {}
            for arch in ARCHES:
                name = p24.stem(panel, arch) if source is p24 else panel
                file = paths[arch] / phase / f"{name}.csv"
                rows = read(file)
                if source is p23:
                    normalized[arch] = source.canonical(panel, rows)
                else:
                    normalized[arch] = source.canonical(arch, panel, rows)
                tables[arch] = {tuple(row[k] for k in keys): row for row in rows}
            match(panel, normalized["x86_64"], normalized["aarch64"], "Linux hosts")
            labels = None
            if source is p22 and panel in p22.HOST:
                labels = "arch"
            if source is p24 and panel in p24.NATIVE:
                labels = "target"
            changed = 0
            before = len(changes)
            for key in sorted(tables["x86_64"]):
                x, a = (tables[arch][key] for arch in ("x86_64", "aarch64"))
                require(x.keys() == a.keys(), f"{panel}: different fields")
                different = [k for k in x if k != labels and x[k] != a[k]]
                if different:
                    changed += 1
                    row_key = " ".join(f"{k}={v}" for k, v in zip(keys, key, strict=True))
                    for field in different:
                        changes.append(dict(phase=phase, panel=panel, row_key=row_key, field=field,
                                            x86_64=x[field], aarch64=a[field]))
            panels.append(dict(phase=phase, panel=panel, rows=count, identical=count - changed,
                               different=changed, differing_fields=len(changes) - before,
                               host_label=labels or ""))
    write(out, "platform-comparison", panels)
    write(out, "platform-differences", changes)


def public(paths, out):
    summary = []
    for arch in ARCHES:
        public = read(paths[arch] / "c-read.csv")
        frames = read(paths[arch] / "c-sequences-public.csv")
        exports = read(paths[arch] / "abi/c-abi-rust.csv")
        require(Counter(r["elf_type"] for r in exports) == {"FUNC": 465, "OBJECT": 1}, arch)
        for name in ("c-read.csv", "c-sequences-public.csv"):
            require(digest(paths[arch] / name) == digest(DOCS / name), f"{arch}: regression in {name}")
        for codec in ("HEIC", "AVIF"):
            counts = Counter(r["result"] for r in public if r["set"] == codec)
            summary.append(dict(arch=arch, codec=codec, files=sum(counts.values()), exact=counts["exact"],
                                both_rejected=counts["both-rejected"], only_rust=counts["only-rust"],
                                only_original=counts["only-original"], frames=sum(r["codec"] == codec for r in frames),
                                functions=465, objects=1))
    write(out, "public", summary)


def cold_seeks(paths, out):
    """Every fresh-process observation is retained, including timeouts."""
    files = {"switch.mov", "switches-stsd-flat.mp4", "switches-hvc1-flat.mp4", "switches-hev1-flat.mp4"}
    trials = set(product(files, map(str, range(1, 17))))
    inputs, results = {}, []
    frame = "7c337dd8d6417981dcb7ad844012035a1c18d64675d6b5b83d2014b72326660e"
    for arch in ARCHES:
        table = keyed(paths[arch] / "p24-gst-entry.csv", 64, "file trial")
        require(set(table) == trials, "incomplete player trials")
        for key, r in table.items():
            require(r["arch"] == arch and r["target_ms"] == "80" and r["decoder_plugin"], key)
            require(inputs.setdefault(r["file"], r["input_sha256"]) == r["input_sha256"], key)
            require(r["libde265"] == "1.1.3" and r["direct_frames"] == "64" and r["direct_sha256"] ==
                    "fdcec2181578fb26ef1c7803b1a871a93eaefba1bce4e794c6c350098957f75b", key)
            require(r["gst"] in ("match", "no-output", "no-preroll", "timeout"), key)
            require(r["gst_sha256"] == (frame if r["gst"] == "match" else ""), key)
            require({r["invalid_size"], r["map_error"]} <= {"0", "1"}, key)
            results.append(r)
    write(out, "gst-entry", results)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("downloads", type=Path, help="directory containing extracted workflow artifacts")
    parser.add_argument("--x86", type=Path, required=True, help="local native optional codec reports")
    parser.add_argument("--replay", type=Path, required=True, help="same ARM VVC files replayed on x86-64")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    downloads, out = args.downloads, args.output
    out.mkdir(parents=True, exist_ok=True)
    hosts = {"aarch64": downloads / "conditional-aarch64/p24", "x86_64": args.x86}
    conditional(hosts, out)
    vvc(hosts, args.replay, out)
    linux = {arch: downloads / f"reports-{arch}" for arch in ARCHES}
    public(linux, out)
    cold_seeks(linux, out)
    platform_changes(linux, out)
    windows = downloads / "sdk-windows-x86_64-gnu/apps"
    desktop({**{f"linux-{a}": p / "p24" for a, p in linux.items()},
             "macos-arm64": downloads / "sdk-macos-arm64/apps",
             "windows-gnu": windows, "windows-msvc": windows}, out)
    browser(downloads / "embind-replay", out)
    colors = {}
    for (arch, runner), sharp, mode in product(
            (("aarch64", "ubuntu-24.04-arm"), ("x86_64", "ubuntu-24.04")), ("ON", "OFF"), ("separate", "native")):
        colors[arch, mode, sharp] = downloads / f"color-{runner}-{sharp}-{mode}/p20"
    precision(colors, out)


if __name__ == "__main__":
    main()
