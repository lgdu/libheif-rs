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


def avif(path, fmt, w, h, pattern):
    """Generate one still, explicitly labelling the YUV conversion."""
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
            "-color_primaries", "bt709", "-c:v", "libaom-av1", "-still-picture", "1",
            "-crf", "30", "-cpu-used", "6", "-threads", "1", path,
        ], stdin=rgb, check=True)


def prepare(directory):
    for fmt in ("yuv420p10le", "yuv444p"):
        for w, h, pattern in PICTURES:
            name = f"{fmt}-{w}x{h}-{pattern}"
            group = directory / name
            group.mkdir()
            file = group / "picture.avif"
            avif(file, fmt, w, h, pattern)
            yield name, "avif-decode", ["--corpus", group], {
                "width": w, "height": h, "format": fmt,
                "nclx": [1, 1, 1, 0] if pattern == "limited" else [1, 13, 6, 1],
                "sha256": hashlib.sha256(file.read_bytes()).hexdigest(),
            }
    for w, h in SMALL:
        yield f"heic-{w}x{h}", "heic-encode", ["--synthetic", f"{w}x{h}"], {
            "width": w, "height": h,
        }


def measure(output, name, case, options, spec, batch):
    path = output / f"{name}-{batch}.json"
    print(name, "batch", batch, flush=True)
    subprocess.run([
        sys.executable, run.__file__, "--compare-rust", "--case", case, *options,
        "--threads", "1", "--quality", "80", "--warmup", "2", "--runs", "7",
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="new results directory")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as folder:
        groups = list(prepare(Path(folder)))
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


if __name__ == "__main__":
    main()
