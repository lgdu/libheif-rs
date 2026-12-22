#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Reproduce the paired P6 measurements with generated inputs only."""
import argparse
import csv
import hashlib
import json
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


def convert(fmt, w, h, pattern, output, stdout=None):
    """Convert the same source RGB pattern with an explicit YUV matrix and range."""
    limited = pattern == "limited"
    colors = ("tv", "bt709", "bt709", "bt709") if limited else (
        "pc", "bt601", "smpte170m", "iec61966-2-1")
    level, matrix, space, trc = colors
    with tempfile.TemporaryFile() as rgb:
        run.pattern(rgb, (w, h), "noise" if pattern == "noise" else "gradient")
        rgb.seek(0)
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-n", "-f", "rawvideo",
            "-pixel_format", "rgb24", "-video_size", f"{w}x{h}", "-i", "pipe:0",
            "-frames:v", "1", "-filter_threads", "1", "-vf",
            f"scale=in_range=pc:out_range={level}:out_color_matrix={matrix},format={fmt},"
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
    """Generate a 10-bit HEIC with the pinned reference encoder, outside timing."""
    fmt = "yuv420p10le" if sys.byteorder == "little" else "yuv420p10be"
    mode = "main10-limited" if pattern == "limited" else "main10"
    args = SimpleNamespace(threads=1, quality=80, warnings=set())
    with tempfile.TemporaryFile() as yuv:
        convert(fmt, w, h, pattern, ["-f", "rawvideo", "-threads", "1", "pipe:1"], yuv)
        with path.open("xb") as dest:
            run.once(args, "heic-encode", yuv, (w, h), dest, mode)


def prepare(directory, suite="first"):
    if suite == "first":
        formats = (("avif", "yuv420p10le", PICTURES), ("avif", "yuv444p", PICTURES))
    else:
        formats = (("heic", "yuv420p10le", PICTURES), ("avif", "yuv444p10le", PICTURES),
                   ("avif", "yuv444p", ((1920, 1080, "noise"),)))
    for codec, fmt, pictures in formats:
        for w, h, pattern in pictures:
            name = f"{fmt}-{w}x{h}-{pattern}"
            if codec == "heic":
                name = "heic-" + name
            group = directory / name
            group.mkdir()
            file = group / f"picture.{codec}"
            if codec == "heic":
                heic10(file, w, h, pattern)
            else:
                avif(file, fmt, w, h, pattern)
            yield name, codec + "-decode", ["--corpus", group], {
                "width": w, "height": h, "format": fmt,
                "nclx": [1, 1, 1, 0] if pattern == "limited" else [1, 13, 6, 1],
                "sha256": hashlib.sha256(file.read_bytes()).hexdigest(),
            }
    if suite != "first":
        return
    for w, h in SMALL:
        yield f"heic-{w}x{h}", "heic-encode", ["--synthetic", f"{w}x{h}"], {
            "width": w, "height": h,
        }


def measure(output, name, case, options, spec, batch, runs=7):
    path = output / f"{name}-{batch}.json"
    if "sha256" in spec:
        source, = options[1].iterdir()
        if hashlib.sha256(source.read_bytes()).hexdigest() != spec["sha256"]:
            raise RuntimeError(f"changed input for {name}")
    print(name, "batch", batch, flush=True)
    subprocess.run([
        sys.executable, run.__file__, "--compare-rust", "--case", case, *options,
        "--threads", "1", "--quality", "80", "--warmup", "2", "--runs", str(runs),
        "--output", path,
    ], check=True)
    report = json.loads(path.read_text(encoding="utf-8"))
    sample, = report["measurements"][case]
    if any(sample[key] != value for key, value in spec.items() if key != "sha256"):
        raise RuntimeError(f"unexpected sample properties for {name}")
    row = {"name": name, "batch": batch, "case": case}
    for key, data in (("reference", report), ("rust", report["rust"])):
        row[key + "_ms"] = data["summary"][case]["core_total_ms"]
        row[key + "_peak_bytes"] = data["summary"][case]["core_peak_bytes"]
    stats = report["comparison"][case]
    for key in ("speedup", "peak_reduction_fraction", "time_pass", "heap_pass", "passed"):
        row[key] = stats[key]
    return row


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
    parser.add_argument("--suite", choices=("first", "second"), default="first",
                        help="second tests 10-bit HEIC 420, 10-bit AVIF 444 and 8-bit AVIF 444 noise")
    parser.add_argument("--tail-runs", type=int, default=0,
                        help="additional paired runs on the second suite's 8-bit AVIF noise image")
    args = parser.parse_args()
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
        with (args.output / "summary.csv").open("x", encoding="utf-8", newline="") as out:
            writer = None
            for batch in (1, 2):
                for group in groups:
                    row = measure(args.output, *group, batch)
                    if writer is None:
                        writer = csv.DictWriter(out, fieldnames=list(row))
                        writer.writeheader()
                    writer.writerow(row)
                    out.flush()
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
