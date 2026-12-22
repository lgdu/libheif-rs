#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run isolated, in-memory libheif benchmarks on Linux. No input files are uploaded."""

import argparse
import json
import os
import platform
import random
import statistics
import struct
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

import fidelity

ROOT = Path(__file__).resolve().parents[2]
WORKER = ROOT / "target/libheif-bench/heif-worker"
DIRECT = WORKER.with_name("codec-worker")
RUST_DECODERS = {fmt + "-decode": ROOT / f"target/release/examples/{fmt}-worker"
                for fmt in ("heic", "avif")}
RUST_ENCODERS = {fmt + "-encode": ROOT / f"target/release/examples/{fmt}-encode-worker"
                 for fmt in ("heic", "avif")}
RUST_WORKERS = {**RUST_DECODERS, **RUST_ENCODERS}
CORE = {key: WORKER.with_name(f"core-{key}-worker") for key in ("time", "heap")}
CASES = ("heic-encode", "heic-decode", "avif-encode", "avif-decode")
FORMATS = {".heic": "heic", ".heif": "heic", ".hif": "heic", ".avif": "avif"}
PIXELS = {".jpg", ".jpeg", ".png", ".ppm"}
PLANE_FORMATS = {(8, 0): "yuv420p", (10, 0): "yuv420p10le", (8, 1): "yuv444p"}
PLANE_LABELS = {"yuv420p": "I420", "yuv420p10le": "I010", "yuv444p": "I444"}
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
    parser.add_argument("--pattern", choices=["gradient", "noise", "limited"], default="gradient",
                        help="synthetic gradient/checkerboard, seeded RGB noise or limited BT.709 gradient")
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--core-only", action="store_true", help="libheif self time and live heap (default)")
    scope.add_argument("--compare-rust", action="store_true",
                       help="paired HEIC/AVIF decode or encode (default avif-decode)")
    scope.add_argument("--end-to-end", action="store_true", help="diagnostic wall time and process RSS")
    scope.add_argument("--compare-codecs", action="store_true",
                       help="diagnostic RGB8, I420 and direct codec trials")
    parser.add_argument("--case", choices=CASES, action="append", help="repeat, default all four")
    parser.add_argument("--warmup", type=int, default=2, help="discarded runs per sample (2)")
    parser.add_argument("--runs", type=int, default=7, help="measured runs per sample (7)")
    parser.add_argument("--threads", type=int, default=1, help="codec thread setting (1)")
    parser.add_argument("--quality", type=int, default=80, help="lossy encoder quality (80)")
    parser.add_argument("--output", type=Path, help="new JSON file (default bench-results/)")
    args = parser.parse_args()
    args.core_only = not (args.compare_codecs or args.end_to_end)
    if args.pattern != "gradient" and not args.synthetic:
        parser.error("--pattern requires --synthetic")
    if args.pattern == "limited" and not args.compare_rust:
        parser.error("--pattern limited is a decode fixture for --compare-rust")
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
    if args.compare_rust:
        if args.case and any(case in RUST_ENCODERS for case in args.case):
            if len(set(args.case)) != 1:
                parser.error("run each encode comparison separately")
            if args.pattern == "limited":
                parser.error("--pattern limited is only for decode comparisons")
        args.case = args.case or ["avif-decode"]
    args.case = list(dict.fromkeys(args.case or CASES))
    args.warnings = set()
    return args


def check_diagnostics(case, warnings, stderr):
    # Never forward arbitrary native diagnostics from private samples.
    if not stderr:
        return
    if case != "heic-encode" or not set(stderr.splitlines()) <= NUMA_WARNINGS:
        raise RuntimeError(f"{case}: unexpected codec diagnostic")
    note = "x265 could not apply NUMA policy. Check CPU affinity before comparing results."
    if note not in warnings:
        warnings.add(note)
        print(f"Warning: {note}", file=sys.stderr)


def invoke(command, warnings, worker=WORKER, **kwargs):
    process = subprocess.run([worker, *command], capture_output=True, text=True,
                             errors="replace", **kwargs)
    if process.returncode:
        reason = "worker failed"
        if process.stdout.startswith("error\t"):
            reason = process.stdout.splitlines()[0].removeprefix("error\t")
        raise RuntimeError(f"{command[0]}: {reason}")
    check_diagnostics(command[0], warnings, process.stderr)
    return process.stdout


def once(args, case, source, size=None, dest=None, mode="rgb"):
    """The worker reads stdin before timing. Only preparation gets an output fd."""
    source.seek(0)
    fds = () if dest is None else (dest.fileno(),)
    command = [case, str(args.threads), str(args.quality),
               *map(str, size or (0, 0)), str(fds[0] if fds else -1), "rgb" if mode in CORE else mode]
    worker = DIRECT if mode == "direct" else CORE.get(mode, WORKER)
    text = invoke(command, args.warnings, worker, stdin=source, pass_fds=fds)
    try:
        fields = list(map(int, text.split()))
        if mode in CORE:
            native, caller, peak, allocations, calls = fields[:5]
            fields = fields[5:]
        w, h, length, ns, plugin_ns, entry_kib, exit_kib, kib = fields
    except ValueError:
        raise RuntimeError(f"{case}: invalid worker response") from None
    if min(w, h, length, ns, kib) <= 0:
        raise RuntimeError(f"{case}: invalid measurement")
    if size and (w, h) != size:
        raise RuntimeError(f"{case}: dimensions changed")
    if dest is not None and dest.seek(0, os.SEEK_END) != length:
        raise RuntimeError(f"{case}: incomplete preparation output")
    if mode == "time":
        if calls < 1 or native <= 0 or caller < 0 or native + caller >= ns or allocations:
            raise RuntimeError(f"{case}: invalid native timing")
        return (w, h), {"core_ns": ns - native - caller, "operation_ns": ns,
                        "native_ns": native, "caller_ns": caller, "native_calls": calls,
                        "output_bytes": length}
    if mode == "heap":
        if peak <= 0 or allocations <= 0 or calls:
            raise RuntimeError(f"{case}: invalid heap tracking")
        return (w, h), {"core_peak_bytes": peak, "allocations": allocations, "output_bytes": length}
    trial = {"elapsed_ns": ns, "peak_rss_kib": kib, "output_bytes": length}
    if mode in ("observed", "i420"):
        if not 0 < plugin_ns <= ns or not 0 < entry_kib <= exit_kib <= kib:
            raise RuntimeError(f"{case}: invalid plugin timing or RSS markers")
        trial.update(plugin_ns=plugin_ns, outside_plugin_ns=ns - plugin_ns,
                     pre_plugin_peak_kib=entry_kib, through_plugin_peak_kib=exit_kib)
    return (w, h), trial


def pattern(dest, size, kind="gradient"):
    """Generate repeatable RGB8 inputs one row at a time."""
    w, h = size
    if kind == "noise":
        generator = random.Random(42)
        for _ in range(h):
            dest.write(generator.randbytes(w * 3))
        return size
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


def require_same(a, b, description):
    a.seek(0)
    b.seek(0)
    while True:
        block = a.read(1024 * 1024)
        if block != b.read(1024 * 1024):
            raise RuntimeError(f"{description} mismatch, refusing to compare")
        if not block:
            return


def rust_once(args, case, stream, size, mode, dest=None):
    stream.seek(0)
    command = [RUST_WORKERS[case], mode, str(args.threads)]
    if case in RUST_ENCODERS:
        command += [str(size[0]), str(size[1]), str(args.quality)]
    if dest is not None:
        command.append("emit")
    p = subprocess.run(command, stdin=stream, stdout=dest or subprocess.PIPE, stderr=subprocess.PIPE)
    if p.returncode:
        # Native diagnostics could contain input or machine details.
        raise RuntimeError(f"Rust {case} {mode} failed, check supported image features and worker build")
    check_diagnostics(case, args.warnings, p.stderr.decode(errors="replace"))
    if dest is not None:
        return
    try:
        w, h, length, ns, native, calls, peak, allocations = map(int, p.stdout.split())
    except ValueError:
        raise RuntimeError("invalid Rust worker response") from None
    if (w, h) != size or length <= 0 or ns <= 0 or (case in RUST_DECODERS and length != w*h*3):
        raise RuntimeError("invalid Rust worker output")
    if mode == "time":
        if not 0 < native < ns or calls <= 0 or peak or allocations:
            raise RuntimeError("invalid Rust native timing")
        return {"core_ns": ns - native, "operation_ns": ns, "native_ns": native,
                "caller_ns": 0, "native_calls": calls, "output_bytes": length}
    if peak < length or allocations <= 0 or native or calls:
        raise RuntimeError("invalid Rust heap tracking")
    return {"core_peak_bytes": peak, "allocations": allocations, "output_bytes": length}


def verify_planes(args, case, stream, size):
    # The legacy HEIC path returns NCLX and visible 8-bit 4:2:0 rows. AVIF
    # may carry a different layout. Never verify it through a conversion to
    # I420, as that could conceal differences in chroma or the two low bits.
    mode = "verify-native" if case == "avif-decode" else "verify420"
    header_size = 9 if mode == "verify-native" else 7
    with tempfile.TemporaryFile() as planes, tempfile.TemporaryFile() as actual:
        once(args, case, stream, size, planes, mode)
        planes.seek(0)
        header = planes.read(header_size)
        if len(header) != header_size:
            raise RuntimeError("incomplete native plane header")
        nclx = list(struct.unpack(">HHHB", header[:7]))
        if args.pattern == "limited" and nclx != [1, 1, 1, 0]:
            raise RuntimeError("expected a limited-range BT.709 fixture")
        depth, layout = header[7:] if mode == "verify-native" else (8, 0)
        fmt = PLANE_FORMATS.get((depth, layout))
        if not fmt or nclx[3] not in (0, 1):
            raise RuntimeError("invalid native plane format")
        w, h = size
        chroma = w*h if layout == 1 else ((w+1)//2) * ((h+1)//2)
        expected = header_size + (w*h + 2*chroma) * (2 if depth == 10 else 1)
        if os.fstat(planes.fileno()).st_size != expected:
            raise RuntimeError("unexpected native plane size")
        rust_once(args, case, stream, size, mode, actual)
        require_same(planes, actual, "Rust NCLX and " + PLANE_LABELS[fmt])
        return {"format": fmt, "bit_depth": depth, "nclx": nclx}


def plane_labels(samples):
    return sorted({PLANE_LABELS[s["format"]] for s in samples})


def measure_core(args, case, stream, size, fixture):
    # Compare full files / valid RGB bytes outside the measurement processes.
    encoding = args.compare_rust and case in RUST_ENCODERS
    with tempfile.TemporaryFile() as decoded:
        reference = fixture
        if reference is None:
            once(args, case, stream, size, decoded)
            reference = decoded
        length = os.fstat(reference.fileno()).st_size
        for mode in CORE:
            with tempfile.TemporaryFile() as output:
                once(args, case, stream, size, output, mode)
                require_same(reference, output, f"{case} {mode} output")
            if args.compare_rust:
                with tempfile.TemporaryFile() as output:
                    rust_once(args, case, stream, size, mode, output)
                    require_same(reference, output, f"Rust {case} {mode} output")
                    if encoding and mode == "time":
                        # Measure both real files, even though byte identity is
                        # required for this matched, deterministic configuration.
                        ref_scores = fidelity.check(once, args, case, stream, reference, size)
                        rust_scores = fidelity.check(once, args, case, stream, output, size)
                        if ref_scores != rust_scores:
                            raise RuntimeError(f"{case}: inconsistent reconstruction")
        plane_info = verify_planes(args, case, stream, size) if args.compare_rust and not encoding else {}

    names = ("rgb", "rust") if args.compare_rust else ("rgb",)
    runs = {key: [] for key in names}
    for index in range(-args.warmup, args.runs):
        # Alternate implementation order independently of instrumentation order.
        trials = {key: {} for key in names}
        for mode in (("time", "heap") if index % 2 == 0 else ("heap", "time")):
            for name in (names if index % 2 == 0 else names[::-1]):
                if name == "rust":
                    metrics = rust_once(args, case, stream, size, mode)
                else:
                    _, metrics = once(args, case, stream, size, mode=mode)
                if metrics["output_bytes"] != length:
                    raise RuntimeError(f"{case}: inconsistent output size")
                trials[name].update(metrics)
        if index >= 0:
            for name in names:
                runs[name].append(trials[name])
    batches = {name: {"input_bytes": os.fstat(stream.fileno()).st_size, "runs": trials, **plane_info}
               for name, trials in runs.items()}
    if encoding:
        batches["rgb"]["reconstruction"] = ref_scores
        batches["rust"]["reconstruction"] = rust_scores
    return batches


def compare(args, case, stream, size, fixture):
    # Complete all verification in separate, untimed processes. Compare the
    # actual payload, not just the file size, dimensions or requested quality.
    with tempfile.TemporaryFile() as boundary, tempfile.TemporaryFile() as reference, \
            tempfile.TemporaryFile() as actual:
        once(args, case, stream, size, boundary, "capture")
        if case.endswith("-encode"):
            decode = case.replace("-encode", "-decode")
            once(args, decode, fixture, size, reference, "capture")
            with tempfile.TemporaryFile() as planar_file, tempfile.TemporaryFile() as payload:
                once(args, case, boundary, size, planar_file, "i420")
                once(args, decode, planar_file, size, payload, "capture")
                require_same(reference, payload, f"{case} I420 bitstream")
            planar_input = boundary
        else:
            once(args, case, stream, size, reference, "i420")
            planar_input = stream
        once(args, case, boundary, size, actual, "direct")
        require_same(reference, actual, f"{case} direct output")

        streams = {"rgb": stream, "i420": planar_input, "direct": boundary}
        results = {mode: {"input_bytes": os.fstat(f.fileno()).st_size, "runs": []}
                   for mode, f in streams.items()}
        # Rotate which process runs first, and discard every warmup.
        modes = list(streams)
        for i in range(-args.warmup, args.runs):
            offset = i % len(modes)
            for mode in modes[offset:] + modes[:offset]:
                worker_mode = "observed" if mode == "rgb" else mode
                _, trial = once(args, case, streams[mode], size, mode=worker_mode)
                if i >= 0:
                    results[mode]["runs"].append(trial)
        return results


def benchmark_sample(args, path, sample_id, results):
    def record(case, stream, size, fixture=None):
        if args.compare_codecs:
            batches = compare(args, case, stream, size, fixture)
        elif args.core_only:
            batches = measure_core(args, case, stream, size, fixture)
        else:
            runs = measure(args, case, stream, size)
            batches = {"rgb": {"input_bytes": os.fstat(stream.fileno()).st_size,
                               "runs": runs}}
        for mode, batch in batches.items():
            results[mode][case].append({"sample": sample_id, "width": size[0],
                                        "height": size[1], **batch})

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
            size = pattern(raw, args.synthetic, args.pattern)

        for fmt in ("heic", "avif"):
            encode, decode = fmt + "-encode", fmt + "-decode"
            # With native inputs, decode the originals only. With RGB inputs,
            # create a fixed compressed fixture once, outside all timed trials.
            decode_fixture = not args.corpus and decode in args.case
            if encode not in args.case and not decode_fixture:
                continue
            with tempfile.TemporaryFile() as fixture:
                once(args, encode, raw, size, fixture, "limited" if args.pattern == "limited" else "rgb")
                once(args, decode, fixture, size)  # independent round-trip check
                if encode in args.case:
                    record(encode, raw, size, fixture)
                if decode_fixture:
                    record(decode, fixture, size)


def summarize(samples):
    core = "core_ns" in samples[0]["runs"][0]
    key = "core_ns" if core else "elapsed_ns"
    medians = [statistics.median(r[key] for r in s["runs"]) for s in samples]
    ordered = sorted(medians)
    total_ms = sum(medians) / 1e6
    result = {
        "samples": len(samples),
        "p50_ms": statistics.median(ordered) / 1e6,
        "p95_ms": ordered[(95 * len(ordered) - 1) // 100] / 1e6,
        "slowest_sample": samples[medians.index(max(medians))]["sample"],
    }
    if core:
        peak = max(r["core_peak_bytes"] for s in samples for r in s["runs"])
        result.update(core_total_ms=total_ms, core_peak_bytes=peak, core_peak_mib=peak / 2**20,
                      target_core_ms=total_ms / 2, target_core_peak_bytes=peak * 7 // 10)
        return result
    peak = max(r["peak_rss_kib"] for s in samples for r in s["runs"])
    result.update(total_ms=total_ms, peak_rss_mib=peak / 1024)
    if "plugin_ns" in samples[0]["runs"][0]:
        for key in ("plugin", "outside_plugin"):
            result[key + "_ms"] = sum(statistics.median(r[key + "_ns"] for r in s["runs"])
                                       for s in samples) / 1e6
        for key in ("pre_plugin_peak", "through_plugin_peak"):
            result[key + "_mib"] = max(r[key + "_kib"] for s in samples for r in s["runs"]) / 1024
    return result


def compare_core(reference, rust):
    time_pass = rust["core_total_ms"] <= reference["target_core_ms"]
    heap_pass = rust["core_peak_bytes"] <= reference["target_core_peak_bytes"]
    return {
        "speedup": reference["core_total_ms"] / rust["core_total_ms"],
        "peak_reduction_fraction": 1 - rust["core_peak_bytes"] / reference["core_peak_bytes"],
        "time_pass": time_pass, "heap_pass": heap_pass, "passed": time_pass and heap_pass,
    }


def differences(rgb, i420, direct):
    """Differences of independent process peaks are not allocation counts."""
    time = rgb["total_ms"]
    rss = rgb["peak_rss_mib"]
    return {
        "rgb_minus_i420_ms": time - i420["total_ms"],
        "i420_minus_direct_ms": i420["total_ms"] - direct["total_ms"],
        "rgb_minus_direct_ms": time - direct["total_ms"],
        "rgb_over_direct": time / direct["total_ms"],
        "direct_time_share": direct["total_ms"] / time,
        "rgb_minus_direct_peak_mib": rss - direct["peak_rss_mib"],
        "peak_reduction_fraction": 1 - direct["peak_rss_mib"] / rss,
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


def check_rust_workers(args, versions):
    # The pinned HEVC plugin reports the runtime de265_get_version()
    # after a fixed prefix. The AV1 plugin reports its ABI separately.
    versions["libde265_runtime"] = versions["libde265"].split(", version ")[-1]
    if "avif-encode" in args.case:
        versions["aom_runtime"] = versions["aom"].removeprefix("AOMedia Project AV1 Encoder ")
    if "heic-encode" in args.case:
        versions["x265_runtime"] = versions["x265"].removeprefix("x265 HEVC encoder (").removesuffix(")")
    if args.case[0] in RUST_ENCODERS:
        versions.update(fidelity.dependencies(args.case[0]))
    for case in args.case:
        worker = RUST_WORKERS[case]
        fmt = case.split("-")[0]
        backend = "libde265" if fmt == "heic" else "dav1d"
        features = "bench"
        if case in RUST_ENCODERS:
            backend = "x265" if fmt == "heic" else "aom"
            features = "bench,encode"
        if not worker.is_file():
            raise RuntimeError(f"build with cargo build --release --locked -p heif-{fmt} "
                               f"--features {features} --example {worker.name}")
        info = invoke(["info"], args.warnings, worker).strip().split("\t")
        if len(info) != 3 or info[0] != versions[backend + "_runtime"]:
            raise RuntimeError(f"expected Rust and libheif workers with matching {backend} versions")
        if versions.setdefault("rust_color_kernel", info[1]) != info[1] or versions.setdefault("rustc", info[2]) != info[2]:
            raise RuntimeError("rebuild both Rust workers with the same toolchain and color kernel")
        versions["rust_" + backend] = info[0]


def main():
    args = arguments()
    if (not sys.platform.startswith("linux") or not WORKER.is_file() or
            (args.core_only and not all(w.is_file() for w in CORE.values())) or
            (args.compare_codecs and not DIRECT.is_file())):
        raise RuntimeError("run benchmarks/libheif/build.sh on Linux first")
    files = inputs(args)
    now = datetime.now(timezone.utc)
    output = args.output or ROOT / "bench-results" / now.strftime("libheif-%Y%m%dT%H%M%S%fZ.json")
    if output.exists():
        raise RuntimeError("output exists, choose a new --output file")
    output.parent.mkdir(parents=True, exist_ok=True)
    versions = dict(line.split("\t", 1) for line in invoke(["info"], args.warnings).splitlines())
    if args.compare_rust:
        check_rust_workers(args, versions)
    mode = "corpus" if args.corpus else "rgb-dir" if args.rgb_dir else "synthetic-v1"
    if args.pattern == "noise":
        mode = "synthetic-noise-v1"
    elif args.pattern == "limited":
        mode = "synthetic-limited-bt709-v1"
    commit = revision()
    scope = "libheif-core" if args.core_only else "codec-diagnostic" if args.compare_codecs else "end-to-end"
    if args.compare_rust:
        lane = args.case[0] if len(args.case) == 1 else "decode"
        scope = lane.removesuffix("-decode") + "-core-comparison"
    print(f"libheif {versions['libheif']}   {scope}   {mode}   {args.warmup} warmups + {args.runs} runs",
          flush=True)
    modes = ("rgb", "i420", "direct") if args.compare_codecs else ("rgb",)
    if args.compare_rust:
        modes = ("rgb", "rust")
    results = {name: {case: [] for case in args.case} for name in modes}
    for number, path in enumerate(files, start=1):
        if len(files) > 1 and sys.stderr.isatty():
            print(f"Sample {number}/{len(files)}", file=sys.stderr)
        try:
            benchmark_sample(args, path, number, results)
        except OSError as exc:
            raise RuntimeError(f"sample {number}: input or temporary file error ({exc.errno})") from None
        except RuntimeError as exc:
            raise RuntimeError(f"sample {number}: {exc}") from None
    summary = {case: summarize(samples) for case, samples in results["rgb"].items()}
    settings = {
        "input": mode, "warmup": args.warmup, "runs": args.runs,
        "quality": args.quality, "codec_threads": args.threads,
        "x265_preset": versions.pop("x265_preset"), "aom_speed": int(versions.pop("aom_speed")),
        "x265_frame_threads": 1, "x265_pools": str(args.threads - 1) if args.threads > 1 else "none",
        "tile_threads": 0, "pixels": "RGB8", "encode_chroma": "420",
    }
    report = {
        "schema": 2, "scope": scope, "time_utc": now.isoformat(), "benchmark_commit": commit,
        "versions": versions,
        "warnings": sorted(args.warnings),
        "system": {"arch": platform.machine(), "kernel": platform.release(), "cpu_model": cpu_model(),
                   "cpu_affinity": sorted(os.sched_getaffinity(0))},
        "settings": settings,
        "summary": summary, "measurements": results["rgb"],
    }
    if args.compare_rust:
        rust_summary = {}
        for case in args.case:
            rust = summarize(results["rust"][case])
            del rust["target_core_ms"], rust["target_core_peak_bytes"]
            rust_summary[case] = rust
        report["rust"] = {"summary": rust_summary, "measurements": results["rust"]}
        report["comparison"] = {case: compare_core(summary[case], rust_summary[case]) for case in args.case}
        if lane in RUST_ENCODERS:
            fmt = lane.split("-")[0].upper()
            report["verified"] = ["RGB8", "I420", "NCLX", fmt, "FFmpeg/" + fidelity.DECODERS[lane]]
            report["settings"]["metrics"] = "RGB8 PSNR, area-weighted RGB8 SSIM (8x8 population)"
            report["settings"]["nclx"] = [1, 13, 6, 1]
            # Both the full file and the independently computed metrics
            # matched exactly for every input, before any performance trials.
            pairs = [(a["reconstruction"], b["reconstruction"]) for a, b in zip(
                results["rgb"][lane], results["rust"][lane], strict=True)]
            comparison = report["comparison"][lane]
            same_quality = all(a["squared_error"] == b["squared_error"] and a["ssim"] == b["ssim"]
                               for a, b in pairs)
            same_size = all(a["file_bytes"] == b["file_bytes"] for a, b in pairs)
            comparison.update(files_identical=True, quality_pass=same_quality, size_pass=same_size,
                              passed=comparison["passed"] and same_quality and same_size)
        else:
            decoded = [s for case in args.case for s in results["rgb"][case]]
            report["verified"] = ["RGB8", *plane_labels(decoded), "NCLX"]
            if args.corpus:
                # Original compressed files are decoded without re-encoding.
                del report["settings"]["encode_chroma"]
    if args.compare_codecs:
        diagnostic = {}
        for name in ("i420", "direct"):
            stats = {k: summarize(v) for k, v in results[name].items()}
            diagnostic[name] = {"summary": stats, "measurements": results[name]}
        diagnostic["verified"] = {case: "bitstream" if case.endswith("-encode") else "I420"
                                  for case in args.case}
        diagnostic["differences"] = {
            case: differences(summary[case], diagnostic["i420"]["summary"][case],
                              diagnostic["direct"]["summary"][case])
            for case in args.case
        }
        report["diagnostics"] = diagnostic
    with output.open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2, allow_nan=False)
        out.write("\n")
    if args.core_only:
        print(f"{'case':14} {'images':>6} {'core ms':>12} {'heap MiB':>12} {'goal ms':>12} {'goal MiB':>12}")
        for case, s in summary.items():
            print(f"{case:14} {s['samples']:6d} {s['core_total_ms']:12.3f} {s['core_peak_mib']:12.3f}"
                  f" {s['target_core_ms']:12.3f} {s['target_core_peak_bytes'] / 2**20:12.3f}")
    else:
        print(f"{'case':14} {'images':>6} {'total ms':>12} {'p50 ms':>12} {'p95 ms':>12} {'peak MiB':>12}")
        for case, s in summary.items():
            print(f"{case:14} {s['samples']:6d} {s['total_ms']:12.3f} {s['p50_ms']:12.3f}"
                  f" {s['p95_ms']:12.3f} {s['peak_rss_mib']:12.3f}")
    if args.compare_rust:
        for case, rust in report["rust"]["summary"].items():
            fmt = case.split("-")[0].upper()
            print(f"Rust {fmt:9} {rust['samples']:6d} {rust['core_total_ms']:12.3f} {rust['core_peak_mib']:12.3f}")
        for case, comparison in report["comparison"].items():
            if case in RUST_ENCODERS:
                checks = f"{case.split('-')[0].upper()} files, RGB8, I420 and NCLX"
                for sample in results["rust"][case]:
                    s = sample["reconstruction"]
                    psnr = "inf" if s["psnr_db"] is None else f"{s['psnr_db']:.4f}"
                    print(f"Sample {sample['sample']} both {s['file_bytes']} B, "
                          f"RGB PSNR {psnr} dB, SSIM {s['ssim']:.6f}")
            else:
                checks = "RGB8, " + ", ".join(plane_labels(results["rgb"][case])) + " and NCLX"
            print(f"{case} {checks} identical. Speedup {comparison['speedup']:.3f}x, "
                  f"peak reduction {comparison['peak_reduction_fraction']:.2%}. "
                  f"Time {'PASS' if comparison['time_pass'] else 'MISS'}, "
                  f"heap {'PASS' if comparison['heap_pass'] else 'MISS'}")
    if args.compare_codecs:
        print("All codec inputs checked. Times in ms, peak RSS in MiB.")
        print(f"{'case':14} {'RGB ms':>10} {'I420 ms':>10} {'direct ms':>10}"
              f" {'RGB MiB':>10} {'I420 MiB':>10} {'direct MiB':>10} {'RGB/direct':>11}")
        for case, rgb in summary.items():
            rows = [rgb, diagnostic["i420"]["summary"][case], diagnostic["direct"]["summary"][case]]
            values = "".join(f" {r[key]:10.3f}" for key in ("total_ms", "peak_rss_mib") for r in rows)
            print(f"{case:14}{values} {diagnostic['differences'][case]['rgb_over_direct']:10.2f}x")
        print("RGB path: median time outside codec plugin calls (summed per image)")
        for case, rgb in summary.items():
            print(f"{case:14} {rgb['outside_plugin_ms']:10.3f} ms")
    if args.output is None:
        print(f"JSON: bench-results/{output.name}")


if __name__ == "__main__":
    try:
        main()
    except RuntimeError as error:
        sys.exit(f"benchmark stopped: {error}")
    except OSError as error:
        sys.exit(f"benchmark stopped: file or subprocess error ({error.errno})")
