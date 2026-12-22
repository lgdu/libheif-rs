#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run isolated, in-memory libheif benchmarks on Linux. No input files are uploaded."""

import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKER = ROOT / "target/libheif-bench/heif-worker"
CASES = ("heic-encode", "heic-decode", "avif-encode", "avif-decode")
FORMATS = {".heic": "heic", ".heif": "heic", ".hif": "heic", ".avif": "avif"}
PIXELS = {".jpg", ".jpeg", ".png", ".ppm"}
NUMA_WARNINGS = {
    "x265 [error]: unable to set thread affinity for NUMA node mask",
    "set_mempolicy: Operation not permitted",
}


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--synthetic", metavar="WxH", help="deterministic RGB8 test pattern")
    source.add_argument("--corpus", type=Path, help="local HEIC and AVIF files")
    source.add_argument("--rgb-dir", type=Path, help="local RGB JPEG, PNG or PPM files (Pillow)")
    parser.add_argument("--case", choices=CASES, action="append", help="repeat, default all four")
    parser.add_argument("--warmup", type=int, default=2, help="discarded runs per sample (2)")
    parser.add_argument("--runs", type=int, default=7, help="measured runs per sample (7)")
    parser.add_argument("--threads", type=int, default=1, help="codec thread setting (1)")
    parser.add_argument("--quality", type=int, default=80, help="lossy encoder quality (80)")
    parser.add_argument("--output", type=Path, help="new JSON file (default bench-results/)")
    args = parser.parse_args()
    if args.runs < 1 or args.warmup < 0:
        parser.error("runs must be positive and warmup nonnegative")
    if not 1 <= args.threads <= 64 or not 0 <= args.quality <= 100:
        parser.error("threads must be 1..64 and quality 0..100")
    if args.synthetic is not None:
        try:
            w, h = map(int, args.synthetic.lower().split("x"))
            if min(w, h) <= 0 or w * h > 142_606_336:
                raise ValueError
            args.synthetic = (w, h)
        except ValueError:
            parser.error("expected positive WIDTHxHEIGHT up to 142606336 pixels")
    args.case = list(dict.fromkeys(args.case or CASES))
    args.warnings = set()
    return args


def invoke(command, warnings, **kwargs):
    process = subprocess.run([WORKER, *command], capture_output=True, text=True,
                             errors="replace", **kwargs)
    if process.returncode:
        reason = "worker failed"
        if process.stdout.startswith("error\t"):
            reason = process.stdout.splitlines()[0].removeprefix("error\t")
        raise RuntimeError(f"{command[0]}: {reason}")
    if process.stderr:
        # Never forward arbitrary native diagnostics from private samples.
        if command[0] != "heic-encode" or not set(process.stderr.splitlines()) <= NUMA_WARNINGS:
            raise RuntimeError(f"{command[0]}: unexpected codec diagnostic")
        note = "x265 could not apply NUMA policy. Check CPU affinity before comparing results."
        if note not in warnings:
            warnings.add(note)
            print(f"Warning: {note}", file=sys.stderr)
    return process.stdout


def once(args, case, source, size=None, dest=None):
    """The worker reads stdin before timing. Only preparation gets an output fd."""
    source.seek(0)
    fds = () if dest is None else (dest.fileno(),)
    command = [case, str(args.threads), str(args.quality),
               *map(str, size or (0, 0)), str(fds[0] if fds else -1)]
    text = invoke(command, args.warnings, stdin=source, pass_fds=fds)
    try:
        w, h, length, ns, kib = map(int, text.split())
    except ValueError:
        raise RuntimeError(f"{case}: invalid worker response") from None
    if min(w, h, length, ns, kib) <= 0:
        raise RuntimeError(f"{case}: invalid measurement")
    if size and (w, h) != size:
        raise RuntimeError(f"{case}: dimensions changed")
    if dest is not None and dest.seek(0, os.SEEK_END) != length:
        raise RuntimeError(f"{case}: incomplete preparation output")
    return (w, h), {"elapsed_ns": ns, "peak_rss_kib": kib, "output_bytes": length}


def pattern(dest, size):
    """RGB8 gradient and checkerboard. Work one row at a time."""
    w, h = size
    red = bytes(x * 255 // max(w - 1, 1) for x in range(w))
    blue = bytes(32 + 192 * ((x // 16) % 2) for x in range(w))
    stripes = (blue, bytes(256 - v for v in blue))
    row = bytearray(w * 3)
    row[0::3] = red
    for y in range(h):
        row[1::3] = bytes([y * 255 // max(h - 1, 1)]) * w
        row[2::3] = stripes[(y // 16) % 2]
        dest.write(row)
    return size


def load_rgb(dest, path):
    try:
        from PIL import Image, ImageOps
    except ImportError:
        raise RuntimeError("--rgb-dir requires Pillow") from None
    try:
        with Image.open(path) as image:
            if image.mode != "RGB" or "transparency" in image.info:
                raise RuntimeError("expected RGB8 without transparency")
            oriented = ImageOps.exif_transpose(image)
            dest.write(oriented.tobytes())
            return oriented.size
    except (Image.DecompressionBombError, ValueError, SyntaxError):
        raise RuntimeError("unsupported RGB input") from None


def inputs(args):
    if args.synthetic:
        return [None]
    directory = args.corpus or args.rgb_dir
    if not directory.is_dir():
        raise RuntimeError("input directory does not exist")
    files = sorted(p for p in directory.iterdir()
                   if not p.is_symlink() and p.is_file()
                   and p.suffix.lower() in (FORMATS if args.corpus else PIXELS))
    if not files:
        raise RuntimeError("no supported input files in directory")
    if args.corpus:
        available = {FORMATS[p.suffix.lower()] for p in files}
        for case in args.case:
            if case.endswith("-decode") and case.split("-")[0] not in available:
                raise RuntimeError(f"no inputs for {case}, select available lanes with --case")
    return files


def measure(args, case, source, size):
    for _ in range(args.warmup):
        once(args, case, source, size)
    return [once(args, case, source, size)[1] for _ in range(args.runs)]


def benchmark_sample(args, path, sample_id, results):
    def record(case, stream, size):
        runs = measure(args, case, stream, size)
        results[case].append({"sample": sample_id, "width": size[0], "height": size[1],
                              "input_bytes": os.fstat(stream.fileno()).st_size, "runs": runs})

    # Private, short-lived file handles. No source path is passed to the worker.
    with tempfile.TemporaryFile() as raw:
        if args.corpus:
            native_case = FORMATS[path.suffix.lower()] + "-decode"
            encode_needed = any(case.endswith("-encode") for case in args.case)
            if not encode_needed and native_case not in args.case:
                return
            with path.open("rb") as compressed:
                size, _ = once(args, native_case, compressed, dest=raw if encode_needed else None)
                if native_case in args.case:
                    record(native_case, compressed, size)
        elif args.rgb_dir:
            size = load_rgb(raw, path)
        else:
            size = pattern(raw, args.synthetic)

        for fmt in ("heic", "avif"):
            encode, decode = fmt + "-encode", fmt + "-decode"
            # With native inputs, decode the originals only. With RGB inputs,
            # create a fixed compressed fixture once, outside all timed trials.
            decode_fixture = not args.corpus and decode in args.case
            if encode not in args.case and not decode_fixture:
                continue
            with tempfile.TemporaryFile() as fixture:
                once(args, encode, raw, size, fixture)
                once(args, decode, fixture, size)  # independent round-trip check
                if encode in args.case:
                    record(encode, raw, size)
                if decode_fixture:
                    record(decode, fixture, size)


def summarize(samples):
    medians = [statistics.median(r["elapsed_ns"] for r in s["runs"]) for s in samples]
    ordered = sorted(medians)
    peak = max(r["peak_rss_kib"] for s in samples for r in s["runs"])
    total_ms = sum(medians) / 1e6
    return {
        "samples": len(samples),
        "total_ms": total_ms,
        "p50_ms": statistics.median(ordered) / 1e6,
        "p95_ms": ordered[(95 * len(ordered) - 1) // 100] / 1e6,
        "slowest_sample": samples[medians.index(max(medians))]["sample"],
        "peak_rss_mib": peak / 1024,
        "target_total_ms": total_ms / 2,
        "target_peak_rss_mib": peak * 0.70 / 1024,
    }


def cpu_model():
    with open("/proc/cpuinfo", encoding="utf-8") as info:
        for line in info:
            field, _, value = line.partition(":")
            if field.strip() == "model name":
                return value.strip()
    return None


def revision():
    if not (ROOT / ".git").exists():
        return None
    try:
        return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT,
                                       text=True, stderr=subprocess.DEVNULL).strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def main():
    args = arguments()
    if not sys.platform.startswith("linux") or not WORKER.is_file():
        raise RuntimeError("run benchmarks/libheif/build.sh on Linux first")
    files = inputs(args)
    now = datetime.now(timezone.utc)
    output = args.output or ROOT / "bench-results" / now.strftime("libheif-%Y%m%dT%H%M%S%fZ.json")
    if output.exists():
        raise RuntimeError("output exists, choose a new --output file")
    output.parent.mkdir(parents=True, exist_ok=True)
    versions = dict(line.split("\t", 1) for line in invoke(["info"], args.warnings).splitlines())
    mode = "corpus" if args.corpus else "rgb-dir" if args.rgb_dir else "synthetic-v1"
    commit = revision()
    print(f"libheif {versions['libheif']}   {mode}   {args.warmup} warmups + {args.runs} runs",
          flush=True)
    results = {case: [] for case in args.case}
    for number, path in enumerate(files, start=1):
        if len(files) > 1 and sys.stderr.isatty():
            print(f"Sample {number}/{len(files)}", file=sys.stderr)
        try:
            benchmark_sample(args, path, number, results)
        except OSError as exc:
            raise RuntimeError(f"sample {number}: input or temporary file error ({exc.errno})") from None
        except RuntimeError as exc:
            raise RuntimeError(f"sample {number}: {exc}") from None
    summary = {case: summarize(samples) for case, samples in results.items()}
    settings = {
        "input": mode, "warmup": args.warmup, "runs": args.runs,
        "quality": args.quality, "codec_threads": args.threads,
        "x265_preset": versions.pop("x265_preset"), "aom_speed": int(versions.pop("aom_speed")),
        "x265_frame_threads": 1, "x265_pools": str(args.threads - 1) if args.threads > 1 else "none",
        "tile_threads": 0, "pixels": "RGB8", "encode_chroma": "420",
    }
    report = {
        "schema": 1, "time_utc": now.isoformat(), "benchmark_commit": commit, "versions": versions,
        "warnings": sorted(args.warnings),
        "system": {"arch": platform.machine(), "kernel": platform.release(), "cpu_model": cpu_model(),
                   "cpu_affinity": sorted(os.sched_getaffinity(0))},
        "settings": settings,
        "summary": summary, "measurements": results,
    }
    with output.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2, allow_nan=False)
        out.write("\n")
    print(f"{'case':14} {'images':>6} {'total ms':>12} {'p50 ms':>12} {'p95 ms':>12} {'peak MiB':>12}")
    for case, s in summary.items():
        print(f"{case:14} {s['samples']:6d} {s['total_ms']:12.3f} {s['p50_ms']:12.3f}"
              f" {s['p95_ms']:12.3f} {s['peak_rss_mib']:12.3f}")
    if args.output is None:
        print(f"JSON: bench-results/{output.name}")


if __name__ == "__main__":
    try:
        main()
    except RuntimeError as error:
        sys.exit(f"benchmark stopped: {error}")
    except OSError as error:
        sys.exit(f"benchmark stopped: file or subprocess error ({error.errno})")
