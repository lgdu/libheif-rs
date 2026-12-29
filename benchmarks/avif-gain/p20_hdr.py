#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Linux AVIF HDR controls. Separate comparable libheif layers from full HDR rendering."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.append(str(HERE.parent / "heic-public"))
from p20_goals import TRIALS, goals, require

ENGINES = ("reference", "rust")
CLOCK = ("wall_ns process_ns caller_ns dav1d_sum_ns dav1d_union_ns dav1d_cpu_ns calls "
         "callbacks contexts max_threads pools children child_ns").split()
CROPS = {"S": (512, 384, 3), "P": (1536, 1152, 1), "T": (1920, 1056, 3)}
RAW_SHA = {
    "S": "8aa960ac0da881d5595256242f8c8c0bfda0df5e86059fb0309a0e335aa158d0",
    "P": "98f8e49f1f00d133ba05d933efad16c40404f2c21c92b37d5c98c6a22937ddd4",
    "T": "1bd13666adc7b2a6908df2925e7c0de4f55494dcbd8cba1dbb5dbedfa39aba9f",
}
HEIC = {
    "P": ("https://raw.githubusercontent.com/webmproject/CrabbyAvif/"
          "9fb344a1ef42f0b1c7954c174e2f4cae5241fc4e/tests/data/heic/"
          "yuv420_image_with_yuv400_gainmap.heic",
          "55691231e86dbdcab254d26887174779dc2c612876c4ddb8e7ef72f7c11844b5"),
    "T": ("https://raw.githubusercontent.com/openharmony/applications_app_samples/"
          "a826ab0e75fe51d028c1c5af58188e908736b53b/"
          "code/BasicFeature/Media/Image/photomodify/src/main/resources/rawfile/"
          "HEIFISOMultiChannelBaseColor0512V12.heic",
          "ccd4695f68adc5350100eb9023a99d66416bda3693df078672ff334aaaaeec6a"),
}
PUBLIC = {r["case"]: r for r in json.loads((HERE / "public.json").read_text()) if r["measure"]}
# Number of independently coded layers/tiles, including alpha.
CONTEXTS = {**dict.fromkeys(PUBLIC, 2), **dict.fromkeys(CROPS, 5),
            "A1": 25, "A2": 28, "A3": 6, "A4": 3}
GRID = {"A1", "A2", "A3", *CROPS}
WARMUPS = 2


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def prepare(work, public, official, raw, download):
    # Reuse the historical checksums, colour conversion and crop coordinates.
    from public import fetch
    from run import Bench, synthetic
    from transparent import samples
    for folder in (public, official):
        folder.mkdir(exist_ok=True, parents=True)
    with ThreadPoolExecutor(max_workers=3) as pool:
        originals = dict(zip(PUBLIC, pool.map(lambda r: fetch(r, public, download), PUBLIC.values())))
    files = {k: (path, PUBLIC[k]["width"], PUBLIC[k]["height"]) for k, path in originals.items()}
    files.update({k: (p, w, h) for k, p, w, h in samples(official, download)})
    for key, (w, h, _) in CROPS.items():
        if raw:
            path = raw / key
        else:
            path = work / (key + ".rgb+gain")
            if key == "S":
                path.write_bytes(synthetic())
            else:
                url, expected = HEIC[key]
                source = work / (key + ".heic")
                if download and not source.exists():
                    subprocess.run(["curl", "-fsSL", "--proto", "=https", "--proto-redir", "=https",
                                    "--retry", "3", "--max-filesize", "1048576", "--max-time", "90",
                                    url, "-o", source], check=True)
                require(digest(source) == expected, f"{key} source")
                path.write_bytes(Bench.crop(key, source, work / "bin/heic-prepare"))
        require(digest(path) == RAW_SHA[key], f"{key} historical crop changed")
        files[key] = (path, w, h)
    require(files.keys() == CONTEXTS.keys(), "incomplete HDR panel")
    return files


def make_grid(work, path, key, n):
    w, h, c = CROPS[key]
    dest = work / f"{key}-{n}.avif"
    with path.open("rb") as raw, dest.open("wb") as out:
        subprocess.run([work / "bin/encode-rust", *map(str, (n, w, h, c, 90)), "file"],
                       stdin=raw, stdout=out, check=True, timeout=180)
    return dest


def call(command, src, env):
    with src.open("rb") as f:
        r = subprocess.run(command, stdin=f, capture_output=True, env=env, timeout=180)
    require(r.returncode == 0, f"{command} exited {r.returncode}, {r.stderr[:250]!r}")
    return r.stdout, r.stderr


def linkage(work, programs, envs):
    libs = {}
    for kind in ("full", "layers"):
        for engine in ENGINES:
            path = programs[kind][engine]
            text = subprocess.check_output(["ldd", path], text=True, env=envs[kind])
            require("not found" not in text, "missing codec")
            names = re.findall(r"lib(heif|aom|dav1d|avif_meter)\.so[^ ]* => (\S+)", text)
            items = {k: Path(p) for k, p in names}
            expected = {"dav1d"}
            if engine == "reference":
                expected |= {"heif", "aom"}
            if kind == "layers":
                expected.add("avif_meter")
                require(items["avif_meter"].samefile(work / "meter/libavif_meter.so"), "wrong clock")
            require(items.keys() == expected, f"{kind} {engine} dependencies")
            if "heif" in items:
                require(items["heif"].samefile(work / "meter/libheif.so.1") == (kind == "layers"),
                        "measured libheif on wrong path")
            libs[kind + "_" + engine] = dict(worker=digest(path), **{k: digest(p) for k, p in items.items()})
    require(len({v["dav1d"] for v in libs.values()}) == 1, "different dav1d binaries")
    return libs


def values(x, case, n):
    """The two calls can run tile workers and codec pools at different times."""
    require(x["contexts"] == CONTEXTS[case] and 1 <= x["max_threads"] <= n, "decoder count")
    require(x["calls"] >= 6 * x["contexts"] and x["callbacks"] >= 0, "missing API calls")
    require((x["pools"] == 0) == (x["max_threads"] == 1) == (x["children"] == 0)
            and x["children"] >= x["pools"] and (x["child_ns"] == 0) == (x["children"] == 0),
            "worker clocks")
    require(0 < x["dav1d_union_ns"] <= x["dav1d_sum_ns"], "native wall intervals")
    require(n > 1 and case in GRID or x["dav1d_sum_ns"] == x["dav1d_union_ns"], "serial overlap")
    solo = x["wall_ns"] - x["dav1d_union_ns"]
    cpu = x["process_ns"] - x["dav1d_cpu_ns"] - x["child_ns"]
    require(min(solo, cpu, x["dav1d_cpu_ns"], x["caller_ns"]) > 0, "invalid native timing")
    return {"solo_ns": solo, "cpu_ns": cpu, "self_ns": cpu if case in GRID and n > 1 else solo}


def summarize(row):
    key, n = row["case"], row["cpus"]
    result = {"case": key, "cpus": n, "clock": "process" if n > 1 and key in GRID else "wall"}
    for engine in ENGINES:
        trials = row["trials"][engine]
        times = [values(t, key, n) for t in trials]
        require(times and all(t["ns"] > 0 and t["kib"] > 0 for t in trials), "empty trial")
        require(engine != "reference" or all(t["max_threads"] == 1 for t in trials), "native budget")
        for field in times[0]:
            result[engine + "_" + field] = statistics.median(t[field] for t in times)
        result[engine + "_ns"] = statistics.median(t["ns"] for t in trials)
        result[engine + "_kib"] = max(t["kib"] for t in trials)
    for name in ("solo", "cpu", "self", "overall"):
        suffix = "ns" if name == "overall" else name + "_ns"
        result[name + "_speedup"] = result["reference_" + suffix] / result["rust_" + suffix]
    result["saving"] = 1 - result["rust_kib"] / result["reference_kib"]
    time, rss = goals(result["reference_self_ns"], result["rust_self_ns"],
                      result["reference_kib"], result["rust_kib"])
    result.update(self_ok=time, memory_ok=rss, both_ok=time and rss)
    return result


def check_meter(message, key, n):
    tag, *numbers = message.split()
    require(tag == b"AVIF_LAYERS", f"{key} unexpected diagnostic")
    measurement = dict(zip(CLOCK, map(int, numbers), strict=True))
    values(measurement, key, n)
    return measurement


def measure(work, programs, envs, key, source, w, h, n, rounds):
    alpha = key.startswith("A")
    expected = w * h * (8 if alpha else 6)
    mode = "display-rgba" if alpha else "display-hdr"
    timeout = "display-rgba-time" if alpha else "display-time"
    gain_depth = PUBLIC.get(key, {}).get("gain_depth", 8)
    info = {"case": key, "cpus": n, "width": w, "height": h, "file_sha256": digest(source)}
    trials = {tag: [] for tag in ENGINES}
    metadata = []
    for tag in ENGINES:
        data, msg = call([programs["full"][tag], str(n), "meta"], source, envs["full"])
        require(not msg, "unexpected metadata diagnostics")
        metadata.append(list(map(float, data.split())))
    require(metadata[0] == metadata[1] and len(metadata[0]) in (14, 24), f"{key} metadata")
    fields = metadata[0]
    gain_id, channels, depth = int(fields[2]), (len(fields) - 9) // 5, int(fields[-1])
    args = list(map(str, (n, int(alpha), gain_id, channels, depth, gain_depth)))
    info.update(base_depth=depth, gain_depth=gain_depth, channels=channels)
    for kind in ("full", "layers"):
        hashes = []
        for tag in ENGINES:
            binary = programs[kind][tag]
            command = [binary, str(n), mode] if kind == "full" else [binary, *args, "pixels"]
            out, msg = call(command, source, envs[kind])
            if kind == "full":
                require(not msg and len(out) == expected, f"{key} display size")
            else:
                check_meter(msg, key, n)
                require(len(out) > w * h * (4 if alpha else 3) * (2 if depth == 10 else 1), "layers")
            hashes.append(hashlib.sha256(out).hexdigest())
            del out
        require(hashes[0] == hashes[1], f"{key} {kind} pixel mismatch")
        info[kind + "_sha256"] = hashes[0]
    for kind in ("full", "layers"):
        for index in range(-WARMUPS, rounds):
            for tag in ENGINES if index % 2 == 0 else reversed(ENGINES):
                binary = programs[kind][tag]
                if kind == "full":
                    out, msg = call([work / "bin/rss", binary, str(n), timeout], source, envs[kind])
                    width, height, size, ns = map(int, out.split())
                    marker, peak = msg.split()
                    require((width, height, size) == (w, h, expected) and ns > 0
                            and marker == b"peak_kib" and int(peak) > 0, f"{key} full trial")
                    if index >= 0:
                        trials[tag].append({"ns": ns, "kib": int(peak)})
                else:
                    out, msg = call([binary, *args, "time"], source, envs[kind])
                    require(not out, "unexpected meter pixels")
                    measurement = check_meter(msg, key, n)
                    if index >= 0:
                        trials[tag][index].update(measurement)
    info["trials"] = trials
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--raw", type=Path)
    parser.add_argument("--public", type=Path)
    parser.add_argument("--official", type=Path)
    parser.add_argument("--download", action="store_true")
    parser.add_argument("--rounds", type=int, default=TRIALS)
    parser.add_argument("--case", choices=CONTEXTS, action="append")
    args = parser.parse_args()
    os.umask(0o077)
    require(args.rounds > 0 and args.rounds % 2 == 0, "expected positive even rounds")
    work = args.work.resolve()
    arch = platform.machine()
    require(arch in ("x86_64", "aarch64"), "unsupported architecture")
    cores = sorted(os.sched_getaffinity(0))
    parallel = 4 if arch == "x86_64" else 2
    require(len(cores) >= parallel, "insufficient CPUs")
    pool = [0, 1, 3, 4] if arch == "x86_64" and {0, 1, 3, 4} <= set(cores) else cores[:parallel]
    programs = {"full": {"reference": work / "bin/decode-original", "rust": work / "bin/decode-rust"},
                "layers": {tag: work / "meter" / (tag + "-self") for tag in ENGINES}}
    envs = {"full": dict(os.environ),
            "layers": dict(os.environ, LD_LIBRARY_PATH=f"{work}/meter:" + os.environ["LD_LIBRARY_PATH"],
                           LD_BIND_NOW="1")}
    report = {"arch": arch, "pool": pool, "rounds": args.rounds, "warmups": WARMUPS,
              "rows": [], "grid_cross": [],
              "rustc": subprocess.check_output(["rustc", "-V"], text=True).strip(),
              "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
              "links": linkage(work, programs, envs)}
    files = prepare(work, args.public or work / "public", args.official or work / "official",
                    args.raw, args.download)
    encoded = {}
    pixels = {}

    def record(case, cpus, cross=False):
        os.sched_setaffinity(0, cpus)
        path, width, height = files[case]
        encoder = 0
        if case in CROPS:
            encoder = (parallel if len(cpus) == 1 else 1) if cross else len(cpus)
            if not cross:
                encoded[case, encoder] = make_grid(work, path, case, encoder)
            path = encoded[case, encoder]
        row = measure(work, programs, envs, case, path, width, height, len(cpus), args.rounds)
        row["encoder_cpus"] = encoder
        hashes = tuple(row[k] for k in ("file_sha256", "layers_sha256", "full_sha256"))
        require(pixels.setdefault((case, encoder), hashes) == hashes,
                f"{case} decoder CPU budgets disagree")
        report["grid_cross" if cross else "rows"].append(row)
        score = summarize(row)
        print(f"{case:>3} {len(cpus)} CPU  layers {score['self_speedup']:.3f}x  "
              f"RSS {score['reference_kib']} -> {score['rust_kib']} KiB  "
              f"{score['saving']:.2%}  full {score['overall_speedup']:.3f}x  "
              f"both={score['both_ok']}  encoder={encoder}", flush=True)
        args.output.write_text(json.dumps(report, separators=(",", ":")) + "\n")

    for case in args.case or ("L1", "L2", "L3", "L4", "L5", "C", "A1", "A2", "A3", "A4",
                              "S", "P", "T", "K", "Y", "E08", "E06"):
        for cpus in ([pool[-1]], pool):
            record(case, cpus)
    # Q90 libaom output depends on the encoder's CPU budget. Keep the
    # historical cases intact, then decode each exact grid bitstream
    # again with the opposite CPU budget. Never add these to the panel.
    for case in CROPS:
        if (case, 1) in encoded:
            for cpus in ([pool[-1]], pool):
                record(case, cpus, cross=True)


if __name__ == "__main__":
    main()
