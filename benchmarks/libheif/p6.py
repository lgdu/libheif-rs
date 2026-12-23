#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reproduce the paired P6 measurements with generated inputs only."""
import argparse
import concurrent.futures
import csv
import hashlib
import json
from itertools import groupby
import os
import statistics
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace

import run

# Keep P2's gradient, noise, 4K and limited-range groups and add odd edges.
PICTURES = (
    (1920, 1080, "gradient"),
    (1920, 1080, "noise"),
    (3840, 2160, "gradient"),
    (1920, 1080, "limited"),
    (1921, 1081, "gradient"),
)
SMALL = ((1, 1), (32, 32), (49, 98), (63, 64))
ENCODE_PICTURES = (
    (640, 360, "gradient"), (641, 361, "gradient"),
    (320, 240, "noise"), (1920, 1080, "gradient"),
)
ENCODE_MODES = (("yuv420p10le", False), ("yuv420p10le", True), ("rgb24", True), ("yuv420p", True))
NEW_LAYOUTS = ("gray", "gray10le", "yuv422p", "yuv422p10le")
NATIVE_FORMATS = (*NEW_LAYOUTS, "yuv444p", "yuv444p10le")
TWELVE_BIT = ("gray12le", "yuv420p12le", "yuv422p12le", "yuv444p12le")
TEN_BIT = ("gray10le", "yuv420p10le", "yuv422p10le", "yuv444p10le")
WIDE_INPUTS = ((TEN_BIT, ((640, 360, "limited"),)), (TWELVE_BIT, ((641, 361, "gradient"),)))
ODD_PICTURES = ((641, 361, "gradient"),)
# Three common pictures from suite four isolate parity and noisy inputs.
# Retain the full five-picture decode set including 1080p and 4K.
NATIVE_PICTURES = ((640, 360, "gradient"), (641, 361, "gradient"), (320, 240, "noise"))


def convert(fmt, w, h, pattern, output, stdout=None):
    """Convert the same source RGB pattern with an explicit YUV matrix and range."""
    limited = pattern == "limited"
    colors = ("tv", "bt709", "bt709", "bt709") if limited else (
        "pc", "bt601", "smpte170m", "iec61966-2-1")
    level, matrix, space, trc = colors
    # swscale may expand grayscale to full range even for a TV-range
    # request. Derive Y in the desired range before discarding chroma.
    pixel_filter = {
        "gray": "format=yuv420p,extractplanes=y",
        "gray10le": "format=yuv420p10le,extractplanes=y",
        "gray10be": "format=yuv420p10be,extractplanes=y",
        "gray12le": "format=yuv420p12le,extractplanes=y",
        "gray12be": "format=yuv420p12be,extractplanes=y",
    }.get(fmt, f"format={fmt}")
    with tempfile.TemporaryFile() as rgb:
        run.pattern(rgb, (w, h), "noise" if pattern == "noise" else "gradient")
        rgb.seek(0)
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "rawvideo",
            "-pixel_format", "rgb24", "-video_size", f"{w}x{h}", "-i", "pipe:0",
            "-frames:v", "1", "-filter_threads", "1", "-vf",
            f"scale=in_range=pc:out_range={level}:out_color_matrix={matrix},{pixel_filter},"
            f"setparams=range={level}:color_primaries=bt709:color_trc={trc}:colorspace={space}",
            "-color_range", level, "-colorspace", space, "-color_trc", trc,
            "-color_primaries", "bt709", *output,
        ], stdin=rgb, stdout=stdout, check=True)


def avif(path, fmt, w, h, pattern):
    convert(fmt, w, h, pattern, [
        "-c:v", "libaom-av1", "-still-picture", "1", "-crf", "30", "-cpu-used", "6",
        "-threads", "1", path,
    ])


def heic10(path, w, h, pattern):
    heic(path, "yuv420p10le", w, h, pattern)


def heic(path, fmt, w, h, pattern):
    """Generate a HEIC with the pinned reference encoder, outside timing."""
    mode = {"yuv420p": "420", "yuv420p10le": "main10", "gray": "gray", "gray10le": "gray10",
            "yuv422p": "422", "yuv422p10le": "422p10",
            "yuv444p": "444", "yuv444p10le": "444p10",
            "gray12le": "gray12", "yuv420p12le": "420p12",
            "yuv422p12le": "422p12", "yuv444p12le": "444p12"}[fmt]
    if pattern == "limited":
        mode += "-limited"
    if sys.byteorder == "big":
        fmt = fmt.replace("10le", "10be").replace("12le", "12be")
    args = SimpleNamespace(threads=1, quality=80, warnings=set())
    with tempfile.TemporaryFile() as yuv:
        convert(fmt, w, h, pattern, ["-f", "rawvideo", "-threads", "1", "pipe:1"], yuv)
        with path.open("xb") as dest:
            run.once(args, "heic-encode", yuv, (w, h), dest, mode)


def prepare(directory, suite="first"):
    if suite in ("fourth", "fifth-encode", "sixth-encode", "eighth-encode"):
        pictures, settings = ENCODE_PICTURES, ENCODE_MODES
        codecs = ("avif", "heic")
        if suite != "fourth":
            pictures = NATIVE_PICTURES
            if suite == "sixth-encode":
                pictures, codecs = ODD_PICTURES, ("heic",)
            inputs = TWELVE_BIT if suite == "eighth-encode" else NATIVE_FORMATS
            settings = tuple((fmt, lossless) for fmt in inputs for lossless in (False, True))
        for w, h, pattern in pictures:
            # Rotate the HEIC order to avoid assigning all of the larger
            # inputs to one CPU when running with four lanes.
            for codec in codecs:
                modes = settings if codec == "avif" else settings[::-1]
                for fmt, lossless in modes:
                    name = f"{codec}-{fmt}-{'lossless' if lossless else 'q80'}-{w}x{h}-{pattern}"
                    options = ["--synthetic", f"{w}x{h}", "--pattern", pattern, "--input-format", fmt]
                    if lossless:
                        options.append("--lossless")
                    spec = {"width": w, "height": h, "input_format": fmt,
                            "lossless": lossless, "pattern": pattern}
                    compare_buffers = suite in ("sixth-encode", "eighth-encode")
                    if compare_buffers:
                        spec["path"] = "read-only"
                    yield name, codec + "-encode", options, spec
                    if compare_buffers and codec == "heic":
                        yield "in-place-" + name, "heic-encode", [*options, "--in-place"], dict(spec, path="in-place")
        return
    if suite == "first":
        formats = (("avif", "yuv420p10le", PICTURES), ("avif", "yuv444p", PICTURES))
    elif suite == "second":
        formats = (("heic", "yuv420p10le", PICTURES), ("avif", "yuv444p10le", PICTURES),
                   ("avif", "yuv444p", ((1920, 1080, "noise"),)))
    elif suite == "seventh-decode":
        formats = [(codec, fmt, PICTURES) for codec in ("heic", "avif") for fmt in TWELVE_BIT]
    elif suite == "ninth-decode":
        formats = [(codec, fmt, pictures) for codec in ("heic", "avif")
                   for inputs, pictures in WIDE_INPUTS for fmt in inputs]
    elif suite == "sixth-decode":
        formats = [(codec, fmt, PICTURES) for codec in ("heic", "avif")
                   for fmt in ("yuv444p", "yuv444p10le")]
    elif suite == "fifth-decode":
        formats = [("heic", fmt, PICTURES) for fmt in ("yuv444p", "yuv444p10le")]
    elif suite == "third":
        formats = [(codec, fmt, PICTURES) for codec in ("heic", "avif") for fmt in NEW_LAYOUTS]
        formats += [("heic", "yuv420p10le", PICTURES), ("avif", "yuv420p10le", PICTURES),
                    ("avif", "yuv444p10le", PICTURES)]
    else:
        raise ValueError(f"unknown suite: {suite}")
    for codec, fmt, pictures in formats:
        for w, h, pattern in pictures:
            name = f"{fmt}-{w}x{h}-{pattern}"
            if codec == "heic":
                name = "heic-" + name
            group = directory / name
            group.mkdir()
            file = group / f"picture.{codec}"
            if codec == "heic":
                heic(file, fmt, w, h, pattern)
            else:
                avif(file, fmt, w, h, pattern)
            spec = {
                "width": w, "height": h, "format": fmt,
                "nclx": [1, 1, 1, 0] if pattern == "limited" else [1, 13, 6, 1],
                "sha256": hashlib.sha256(file.read_bytes()).hexdigest(),
            }
            if suite == "ninth-decode":
                depth = run.fidelity.NATIVE_LAYOUT[fmt][0]
                for mode in run.WIDE_RGB:
                    options = ["--corpus", group, "--wide-rgb", mode]
                    yield mode + "-" + name, codec + "-decode", options, dict(
                        spec, path=mode, bit_depth=depth, output_bit_depth=max(10, depth))
                continue
            if suite in ("sixth-decode", "seventh-decode"):
                modes = ("planar", "planar-into")
                if suite == "seventh-decode":
                    modes = ("RGB8", *modes, "borrowed")
                for mode in modes:
                    options = ["--corpus", group]
                    if mode != "RGB8":
                        options.append("--" + mode)
                    yield mode + "-" + name, codec + "-decode", options, dict(spec, path=mode)
                continue
            if suite != "third" or fmt in NEW_LAYOUTS:
                yield name, codec + "-decode", ["--corpus", group], spec
            if suite == "fifth-decode" or (suite == "third" and "10" in fmt):
                yield "planar-" + name, codec + "-decode", ["--corpus", group, "--planar"], spec
                yield "borrowed-" + name, codec + "-decode", ["--corpus", group, "--borrowed"], spec
    if suite != "first":
        return
    for w, h in SMALL:
        yield f"heic-{w}x{h}", "heic-encode", ["--synthetic", f"{w}x{h}"], {
            "width": w, "height": h,
        }


def measure(output, name, case, options, spec, batch, runs=7, cpu=None):
    path = output / f"{name}-{batch}.json"
    if "sha256" in spec:
        source, = options[1].iterdir()
        if hashlib.sha256(source.read_bytes()).hexdigest() != spec["sha256"]:
            raise RuntimeError(f"changed input for {name}")
    print(name, "batch", batch, flush=True)
    affinity = [] if cpu is None else ["taskset", "-c", str(cpu)]
    subprocess.run([*affinity,
        sys.executable, run.__file__, "--compare-rust", "--case", case, *options,
        "--threads", "1", *([] if "--lossless" in options else ["--quality", "80"]),
        "--warmup", "2", "--runs", str(runs),
        "--output", path,
    ], check=True)
    report = json.loads(path.read_text(encoding="utf-8"))
    if cpu is not None and report["system"]["cpu_affinity"] != [cpu]:
        raise RuntimeError(f"unexpected CPU affinity for {name}")
    pixels = "borrowed" if "--borrowed" in options else "planar" if "--planar" in options else "RGB8"
    if "input_format" in spec:
        for key in ("input_format", "lossless"):
            if report["settings"][key] != spec[key]:
                raise RuntimeError(f"unexpected {key} for {name}")
        if spec["input_format"] != "rgb24":
            pixels = spec["input_format"]
    if "--planar-into" in options:
        pixels = "planar-into"
    if "--wide-rgb" in options:
        pixels = options[options.index("--wide-rgb") + 1]
        if pixels != spec["path"] or pixels not in report["verified"]:
            raise RuntimeError(f"unexpected wide output for {name}")
    if report["settings"]["pixels"] != pixels:
        raise RuntimeError(f"unexpected output for {name}")
    sample, = report["measurements"][case]
    if any(sample[key] != value for key, value in spec.items() if key not in
           ("sha256", "input_format", "lossless", "pattern", "path")):
        raise RuntimeError(f"unexpected sample properties for {name}")
    row = {"name": name, "batch": batch, "case": case}
    for key, data in (("reference", report), ("rust", report["rust"])):
        row[key + "_ms"] = data["summary"][case]["core_total_ms"]
        summary = data["summary"][case]
        row[key + "_peak_bytes"] = summary["core_peak_bytes"]
        row[key + "_working_peak_bytes"] = summary["working_peak_bytes"]
        row[key + "_excluded_output_bytes"] = data["measurements"][case][0]["runs"][0]["excluded_output_bytes"]
    row["target_working_peak_bytes"] = report["summary"][case]["target_working_peak_bytes"]
    stats = report["comparison"][case]
    for key in ("speedup", "peak_reduction_fraction", "time_pass", "heap_pass", "passed"):
        row[key] = stats[key]
    if "input_format" in spec:
        row.update(spec)
        row.update(sample["reconstruction"])
        for field in ("files_identical", "quality_pass", "size_pass"):
            row[field] = stats[field]
        row["lossless_pass"] = stats.get("lossless_pass")
    if "path" in spec:
        row.update(buffer_costs(report, case, spec["path"]))
        if spec["path"] in run.WIDE_RGB:
            for field in ("width", "height", "format", "bit_depth", "output_bit_depth"):
                row[field] = sample[field]
            row["output_bytes"] = sample["runs"][0]["output_bytes"]
    return row


def buffer_costs(report, case, path):
    """Keep caller preparation separate from the original core targets."""
    variant = path if path in ("in-place", "planar-into") else None
    if report["settings"].get("buffer_mode") != variant:
        raise RuntimeError(f"unexpected buffer mode for {case}")
    sample, = report["rust"]["measurements"][case]
    runs = sample["runs"]
    # Count additional space beyond the common tightly packed input.
    # For decode the caller supplies the complete destination. For encode
    # the caller supplies the same input as before plus the padding capacity.
    capacity = runs[0]["caller_buffer_bytes"] if variant else 0
    extra = capacity - (sample["input_bytes"] if path == "in-place" else 0)
    if extra < 0 or any(t.get("caller_buffer_bytes", 0) != capacity for t in runs):
        raise RuntimeError(f"inconsistent buffer size for {case}")
    return {
        "path": path, "caller_buffer_bytes": capacity, "caller_extra_bytes": extra,
        "buffer_setup_ms": statistics.median(t["buffer_setup_ns"] for t in runs)/1e6 if variant else None,
        "core_with_setup_ms": statistics.median(
            t["core_ns"] + t["buffer_setup_ns"] for t in runs)/1e6 if variant else None,
        "peak_with_extra_bytes": max(t["core_peak_bytes"] for t in runs) + extra,
    }


def batches(output, groups, cpus):
    # Assign all variants of an input to the same CPU in both batches.
    lanes = [[] for _ in cpus]
    files = {}
    def input_key(group):
        return group[0].removeprefix("in-place-") if "input_format" in group[3] else group[2][1]

    for group in groups:
        index = files.setdefault(input_key(group), len(files))
        lanes[index % len(cpus)].append(group)

    def lane(cpu, jobs, batch):
        if batch == 2 and jobs and "path" in jobs[0][3]:
            # Each input's variants are contiguous. Reverse all of them
            # together, keeping the input order and CPU assignment fixed.
            jobs = [job for _, variants in groupby(jobs, input_key) for job in reversed(list(variants))]
        return [measure(output, *job, batch, cpu=cpu) for job in jobs]

    with (output / "summary.csv").open("x", encoding="utf-8", newline="") as out, \
            concurrent.futures.ThreadPoolExecutor(max_workers=len(cpus)) as pool:
        writer = None
        for batch in (1, 2):
            futures = [pool.submit(lane, cpu, jobs, batch) for cpu, jobs in zip(cpus, lanes)]
            results = {row["name"]: row for future in futures for row in future.result()}
            for name, *_ in groups:
                row = results[name]
                if writer is None:
                    writer = csv.DictWriter(out, fieldnames=list(row))
                    writer.writeheader()
                writer.writerow(row)
            out.flush()


def quantiles(report):
    """Nearest-rank latency across individual trials for the one noise image."""
    case = "avif-decode"
    rows = []
    for label, data in (("libheif", report), ("Rust", report["rust"])):
        sample, = data["measurements"][case]
        values = sorted(t["core_ns"] for t in sample["runs"])
        rows.append({"implementation": label, "runs": len(values), **{
            f"p{p}_ms": values[(p * len(values) - 1) // 100] / 1e6 for p in (50, 95, 99, 100)
        }})
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new results directory")
    parser.add_argument("--suite", default="first",
                        choices=("first", "second", "third", "fourth", "fifth-encode", "fifth-decode",
                                 "sixth-encode", "sixth-decode", "seventh-decode", "eighth-encode",
                                 "ninth-decode"),
                        help="second tests 10-bit HEIC 420, AVIF 444 and 8-bit noise; "
                             "third tests monochrome, 422 and all 10-bit planar outputs; "
                             "fourth tests high bit depth and lossless encoding; "
                             "fifth-encode tests native monochrome, 422 and 444; "
                             "fifth-decode tests HEIC 444 in all output modes; "
                             "sixth compares odd HEIC input padding or reusable 444 decode buffers; "
                             "seventh-decode tests 12-bit HEIC and AVIF in all four output modes; "
                             "eighth-encode tests 12-bit HEIC and AVIF, including HEIC in-place; "
                             "ninth-decode tests 10/12-bit RGB and RGBA in both byte orders")
    parser.add_argument("--tail-runs", type=int, default=0,
                        help="additional paired runs on the second suite's 8-bit AVIF noise image")
    parser.add_argument("--cpus", help="optional comma-separated CPU IDs for independent input "
                        "jobs in suites three to nine, e.g. 1,2,4. Default: sequential, inherit affinity")
    args = parser.parse_args()
    cpus = [None]
    if args.cpus is not None:
        try:
            cpus = [int(s) for s in args.cpus.split(",")]
        except ValueError:
            parser.error("--cpus requires comma-separated CPU IDs")
        if (args.suite in ("first", "second") or len(set(cpus)) != len(cpus)
                or not set(cpus) <= os.sched_getaffinity(0)):
            parser.error("--cpus requires suite three to nine and distinct, available CPUs")
    if args.tail_runs and (args.suite != "second" or args.tail_runs < 1):
        parser.error("--tail-runs requires a positive count and --suite second")
    args.output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as folder:
        groups = list(prepare(Path(folder), args.suite))
        manifest = {
            "ffmpeg": subprocess.check_output(["ffmpeg", "-version"], text=True).splitlines()[0],
            "inputs": {name: spec for name, _, _, spec in groups},
        }
        (args.output / "inputs.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        batches(args.output, groups, cpus)
        if args.tail_runs:
            noise, = (group for group in groups if group[3].get("format") == "yuv444p")
            measure(args.output, *noise, "tail", runs=args.tail_runs)
            raw = args.output / f"{noise[0]}-tail.json"
            rows = quantiles(json.loads(raw.read_text(encoding="utf-8")))
            with (args.output / "latency.csv").open("x", encoding="utf-8", newline="") as out:
                writer = csv.DictWriter(out, fieldnames=list(rows[0]))
                writer.writeheader()
                writer.writerows(rows)


if __name__ == "__main__":
    main()
