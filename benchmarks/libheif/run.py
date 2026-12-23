#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Run isolated, in-memory libheif benchmarks on Linux. No input files are uploaded."""

import argparse
import json
import os
import platform
import random
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
from contextlib import nullcontext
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
PLANE_FORMATS = fidelity.PLANE_FORMATS
PLANE_LABELS = {"yuv420p": "I420", "yuv420p10le": "I010", "yuv420p12le": "I012",
                "yuv444p": "I444", "yuv444p10le": "I410", "yuv444p12le": "I412",
                "yuv422p": "I422", "yuv422p10le": "I210", "yuv422p12le": "I212",
                "gray": "Y8", "gray10le": "Y10", "gray12le": "Y12"}
PLANE_HEADER = struct.Struct(">HHHBBB")  # NCLX, depth, layout
WIDE_RGB = {"rgb-le": 6, "rgb-be": 6, "rgba-le": 8, "rgba-be": 8}
NUMA_WARNINGS = {
    "x265 [error]: unable to set thread affinity for NUMA node mask",
    "set_mempolicy: Operation not permitted",
}


def dimensions(value):
    try:
        w, h = map(int, value.lower().split("x"))
        if min(w, h) <= 0 or w * h > 142_606_336:
            raise ValueError
        return w, h
    except ValueError:
        raise argparse.ArgumentTypeError("expected positive WIDTHxHEIGHT up to 142606336 pixels") from None


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--synthetic", type=dimensions, metavar="WxH", help="deterministic test pattern")
    source.add_argument("--corpus", type=Path, help="local HEIC and AVIF files")
    source.add_argument("--rgb-dir", type=Path, help="local RGB JPEG, PNG or PPM files (Pillow)")
    source.add_argument("--raw-input", type=Path, help="one planar frame with --size and --input-format")
    parser.add_argument("--size", type=dimensions, metavar="WxH", help="dimensions of --raw-input")
    parser.add_argument("--input-format", choices=("rgb24", *fidelity.ENCODE_FORMATS),
                        help="paired encoder input, default rgb24, native planes use full-range NCLX 1/13/6")
    parser.add_argument("--pattern", choices=["gradient", "noise", "limited"], default="gradient",
                        help="synthetic gradient/checkerboard, seeded RGB noise or limited BT.709 gradient")
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--core-only", action="store_true", help="libheif self time and peak working heap excluding final output (default)")
    scope.add_argument("--compare-rust", action="store_true",
                       help="paired HEIC/AVIF decode or encode (default avif-decode)")
    scope.add_argument("--end-to-end", action="store_true", help="diagnostic wall time and process RSS")
    scope.add_argument("--compare-codecs", action="store_true",
                       help="diagnostic RGB8, I420 and direct codec trials")
    pixels = parser.add_mutually_exclusive_group()
    parser.add_argument("--alpha-plane", choices=fidelity.ENCODE_FORMATS,
                        help="synthetic full-range native color plus one same-depth alpha plane")
    pixels.add_argument("--rgba", action="store_true",
                        help="paired RGBA8 encode or decode with a real auxiliary alpha plane")
    pixels.add_argument("--planar", action="store_true",
                        help="measure Rust owned native planes with --compare-rust and a decode --case")
    pixels.add_argument("--borrowed", action="store_true",
                        help="measure Rust borrowed plane views with --compare-rust and a decode --case")
    pixels.add_argument("--planar-into", action="store_true",
                        help="decode native planes into a caller-provided buffer with --compare-rust")
    pixels.add_argument("--wide-rgb", choices=WIDE_RGB,
                        help="paired decode to packed RGB or opaque RGBA in 16-bit words")
    pixels.add_argument("--in-place", action="store_true",
                        help="encode native HEIC using caller-provided padding space with --compare-rust")
    parser.add_argument("--case", choices=CASES, action="append", help="repeat, default all four")
    parser.add_argument("--warmup", type=int, default=2, help="discarded runs per sample (2)")
    parser.add_argument("--runs", type=int, default=7, help="measured runs per sample (7)")
    parser.add_argument("--threads", type=int, default=1, help="codec thread setting (1)")
    compression = parser.add_mutually_exclusive_group()
    compression.add_argument("--quality", type=int, help="lossy encoder quality (80)")
    compression.add_argument("--lossless", action="store_true",
                             help="paired encoding preserving RGB8 or native YUV samples exactly")
    parser.add_argument("--output", type=Path, help="new JSON file (default bench-results/)")
    args = parser.parse_args()
    args.core_only = not (args.compare_codecs or args.end_to_end)
    if args.in_place and (not args.compare_rust or set(args.case or []) != {"heic-encode"} or
                          args.input_format not in fidelity.ENCODE_FORMATS):
        parser.error("--in-place requires --compare-rust --case heic-encode and a native --input-format")
    if args.rgba or args.alpha_plane:
        if not args.compare_rust or not args.case or len(set(args.case)) != 1:
            parser.error("alpha requires --compare-rust and one --case")
        if args.input_format or args.raw_input or args.pattern == "limited":
            parser.error("alpha expects RGBA8 or synthetic full-range planes")
        if args.threads != 1:
            parser.error("alpha uses one color thread and default alpha encoder settings")
        if args.alpha_plane:
            if (not args.synthetic or args.rgba or args.planar or args.wide_rgb
                    or ((args.borrowed or args.planar_into) and args.case[0] not in RUST_DECODERS)):
                parser.error("--alpha-plane expects --synthetic and optionally --borrowed or --planar-into for decode")
        if args.corpus and args.case[0] in RUST_ENCODERS:
            parser.error("--rgba --corpus only supports decode, use --rgb-dir for straight RGBA input")
        if args.corpus and (args.lossless or args.quality is not None):
            parser.error("--corpus with --rgba uses existing files; omit --lossless and --quality")
    elif args.lossless or args.input_format or args.raw_input:
        if not args.compare_rust or not args.case or any(case not in RUST_ENCODERS for case in args.case):
            parser.error("--lossless, --input-format and --raw-input require --compare-rust and one encode --case")
    args.input_format = args.input_format or "rgb24"
    if bool(args.raw_input) != bool(args.size):
        parser.error("--size and --raw-input must be used together")
    if args.raw_input and args.input_format == "rgb24":
        parser.error("--raw-input requires a monochrome or YUV --input-format")
    if args.input_format != "rgb24" and not (args.raw_input or args.synthetic):
        parser.error("native planes require --raw-input or --synthetic")
    if args.quality is None and not args.lossless:
        args.quality = 80
    if pixel_mode(args) not in ("RGB8", "rgba", "alpha-planar") and (
            not args.compare_rust or not args.case or any(case not in RUST_DECODERS for case in args.case)):
        flag = "wide-rgb" if args.wide_rgb else pixel_mode(args)
        parser.error(f"--{flag} requires --compare-rust and --case avif-decode or heic-decode")
    if args.pattern != "gradient" and not args.synthetic:
        parser.error("--pattern requires --synthetic")
    if args.pattern == "limited" and not args.compare_rust:
        parser.error("--pattern limited is a decode fixture for --compare-rust")
    if args.runs < 1 or args.warmup < 0:
        parser.error("runs must be positive and warmup nonnegative")
    if not 1 <= args.threads <= 64 or (args.quality is not None and not 0 <= args.quality <= 100):
        parser.error("threads must be 1..64 and quality 0..100")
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


def pixel_mode(args):
    if getattr(args, "alpha_plane", None):
        if args.planar_into:
            return "alpha-planar-into"
        return "alpha-borrowed" if args.borrowed else "alpha-planar"
    if getattr(args, "rgba", False):
        return "rgba"
    if getattr(args, "wide_rgb", None):
        return args.wide_rgb
    if getattr(args, "planar_into", False):
        return "planar-into"
    if getattr(args, "borrowed", False):
        return "borrowed"
    return "planar" if getattr(args, "planar", False) else "RGB8"


def encode_mode(args):
    if getattr(args, "alpha_plane", None) or getattr(args, "rgba", False):
        mode = "rgba" if args.rgba else "alpha-" + args.alpha_plane
        return mode + ("-lossless" if args.lossless else "")
    fmt = getattr(args, "input_format", "rgb24")
    if fmt != "rgb24" and fmt not in fidelity.ENCODE_FORMATS:
        raise RuntimeError("unsupported encoder input format")
    mode = "rgb" if fmt == "rgb24" else "native-" + fmt
    return mode + ("-lossless" if getattr(args, "lossless", False) else "")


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


def heap_metrics(length, peak, allocations, working, excluded, *, owns_output):
    """Check a worker's two independent high-water marks and output attribution."""
    # The pre-output peak can be larger than the remainder at the full peak.
    # Caller-provided and borrowed views have no output allocation in this heap.
    if (excluded != (length if owns_output else 0)
            or not 0 <= working <= peak <= working + excluded
            or peak < excluded or allocations < 0 or (peak == 0) != (allocations == 0)):
        raise RuntimeError("invalid heap tracking or output accounting")
    return {"core_peak_bytes": peak, "working_peak_bytes": working,
            "excluded_output_bytes": excluded, "allocations": allocations, "output_bytes": length}


def once(args, case, source, size=None, dest=None, mode="rgb"):
    """The worker reads stdin before timing. Only preparation gets an output fd."""
    source.seek(0)
    fds = () if dest is None else (dest.fileno(),)
    request = mode
    if mode in CORE:
        pixels = pixel_mode(args)
        request = pixels if pixels in WIDE_RGB else "rgb" if pixels == "RGB8" else "planar"
    if (getattr(args, "alpha_plane", None) or getattr(args, "rgba", False)) and mode in ("rgb", *CORE):
        request = encode_mode(args) if case in RUST_ENCODERS else "rgba" if args.rgba else "alpha-planar"
    elif request == "rgb" and case in RUST_ENCODERS:
        request = encode_mode(args)
    # The wire protocol always carries a quality slot. Lossless workers
    # ignore this placeholder and select the codec's lossless API.
    command = [case, str(args.threads), str(args.quality or 0),
               *map(str, size or (0, 0)), str(fds[0] if fds else -1), request]
    worker = DIRECT if mode == "direct" else CORE.get(mode, WORKER)
    text = invoke(command, args.warnings, worker, stdin=source, pass_fds=fds)
    try:
        fields = list(map(int, text.split()))
        if mode in CORE:
            native, caller, peak, allocations, calls, working, excluded = fields[:7]
            fields = fields[7:]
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
        if (calls < 1 or native <= 0 or caller < 0 or native + caller >= ns
                or peak or allocations or working or excluded):
            raise RuntimeError(f"{case}: invalid native timing")
        return (w, h), {"core_ns": ns - native - caller, "operation_ns": ns,
                        "native_ns": native, "caller_ns": caller, "native_calls": calls,
                        "output_bytes": length}
    if mode == "heap":
        if native or caller < 0 or calls:
            raise RuntimeError(f"{case}: invalid heap tracking")
        return (w, h), heap_metrics(length, peak, allocations, working, excluded, owns_output=True)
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


def rgba_pattern(dest, size, kind):
    """Use the existing color patterns plus a separate coverage gradient or noise."""
    w, h = size
    alpha = bytes(min(255, max(0, (x*3*255 // max(w-1, 1)) - 255)) for x in range(w))
    noise = random.Random(43)
    with tempfile.TemporaryFile() as rgb:
        pattern(rgb, size, kind)
        rgb.seek(0)
        row = bytearray(4*w)
        for _ in range(h):
            color = rgb.read(3*w)
            for channel in range(3):
                row[channel::4] = color[channel::3]
            row[3::4] = noise.randbytes(w) if kind == "noise" else alpha
            dest.write(row)
    return size


def load_rgb(dest, path, rgba=False):
    try:
        from PIL import Image, ImageOps
    except ImportError:
        raise RuntimeError("--rgb-dir requires Pillow") from None
    try:
        with Image.open(path) as image:
            if rgba and image.mode != "RGBA":
                raise RuntimeError("expected a straight RGBA8 image")
            if not rgba and (image.mode != "RGB" or "transparency" in image.info):
                raise RuntimeError("expected RGB8 without transparency")
            oriented = ImageOps.exif_transpose(image)
            dest.write(oriented.tobytes())
            return oriented.size
    except (Image.DecompressionBombError, ValueError, SyntaxError):
        raise RuntimeError("unsupported RGB input") from None


def inputs(args):
    if args.synthetic:
        return [None]
    if args.raw_input:
        if not args.raw_input.is_file():
            raise RuntimeError("expected one regular raw input file")
        return [args.raw_input]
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


def require_same(a, b, description, reference_offset=0):
    a.seek(reference_offset)
    b.seek(0)
    while True:
        block = a.read(1024 * 1024)
        if block != b.read(1024 * 1024):
            raise RuntimeError(f"{description} mismatch, refusing to compare")
        if not block:
            return


def rust_once(args, case, stream, size, mode, dest=None, buffer_bytes=None):
    stream.seek(0)
    pixels = pixel_mode(args)
    alternate = case in RUST_DECODERS and mode in CORE and pixels != "RGB8"
    in_place = case == "heic-encode" and mode in CORE and getattr(args, "in_place", False)
    into = (alternate and pixels in ("planar-into", "alpha-planar-into")) or mode == "verify-planar-into"
    request = f"{mode}-{pixels}" if alternate else f"{mode}-in-place" if in_place else mode
    command = [RUST_WORKERS[case], request, str(args.threads)]
    if into:
        if buffer_bytes is None or buffer_bytes <= 0:
            raise RuntimeError("missing reference plane size")
        command.append(str(buffer_bytes))
        if pixels == "alpha-planar-into":
            command.append(str(fidelity.raw_size(size, args.alpha_plane)))
    if case in RUST_ENCODERS:
        command += [str(size[0]), str(size[1]), str(args.quality or 0)]
        request = encode_mode(args)
        if request != "rgb":
            command.append(request)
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
        fields = list(map(int, p.stdout.split()))
        if in_place or into:
            capacity, setup_ns = fields[10:]
            fields = fields[:10]
        w, h, length, ns, native, calls, peak, allocations, working, excluded = fields
    except ValueError:
        raise RuntimeError("invalid Rust worker response") from None
    packed = None
    if case in RUST_DECODERS:
        packed = 4 if pixels == "rgba" else WIDE_RGB.get(pixels) if alternate else 3
    if (w, h) != size or length <= 0 or ns <= 0 or (packed and length != w*h*packed):
        raise RuntimeError("invalid Rust worker output")
    buffer_stats = {}
    if in_place or into:
        if in_place:
            padded = tuple(max(64, (n+1) & ~1) for n in size)
            buffer_bytes = fidelity.raw_size(padded, args.input_format)
        if capacity != buffer_bytes or (into and capacity != length) or setup_ns < 0:
            raise RuntimeError("invalid Rust caller buffer measurement")
        # Both worker passes check capacity against the same independent
        # size. Only the timing pass supplies setup time to the merged trial.
        # Setup precedes operation_ns, so never subtract it from core_ns.
        if mode == "time":
            buffer_stats = {"caller_buffer_bytes": capacity, "buffer_setup_ns": setup_ns}
    if mode == "time":
        if not 0 < native < ns or calls <= 0 or peak or allocations or working or excluded:
            raise RuntimeError("invalid Rust native timing")
        return {"core_ns": ns - native, "operation_ns": ns, "native_ns": native,
                "caller_ns": 0, "native_calls": calls, "output_bytes": length, **buffer_stats}
    if native or calls:
        raise RuntimeError("invalid Rust heap tracking")
    owned = not into and pixels not in ("borrowed", "alpha-borrowed")
    return heap_metrics(length, peak, allocations, working, excluded, owns_output=owned)


def verify_planes(args, case, stream, size, reference=None):
    # Compare native samples after any clean-aperture crop. Converting to
    # I420 first could conceal differences in chroma or low sample bits.
    mode = "verify-native"
    with (nullcontext(reference) if reference is not None else tempfile.TemporaryFile()) as planes, \
            tempfile.TemporaryFile() as actual:
        once(args, case, stream, size, planes, mode)
        planes.seek(0)
        header = planes.read(PLANE_HEADER.size)
        if len(header) != PLANE_HEADER.size:
            raise RuntimeError("incomplete native plane header")
        *nclx, depth, layout = PLANE_HEADER.unpack(header)
        if args.pattern == "limited" and nclx != [1, 1, 1, 0]:
            raise RuntimeError("expected a limited-range BT.709 fixture")
        fmt = PLANE_FORMATS.get((depth, layout))
        if not fmt or nclx[3] not in (0, 1):
            raise RuntimeError("invalid native plane format")
        expected = PLANE_HEADER.size + fidelity.raw_size(size, fmt)
        if os.fstat(planes.fileno()).st_size != expected:
            raise RuntimeError("unexpected native plane size")
        if pixel_mode(args) == "planar-into":
            rust_once(args, case, stream, size, "verify-planar-into", actual,
                      buffer_bytes=expected - PLANE_HEADER.size)
        else:
            rust_mode = "verify-borrowed" if pixel_mode(args) == "borrowed" else mode
            rust_once(args, case, stream, size, rust_mode, actual)
        require_same(planes, actual, "Rust NCLX and " + PLANE_LABELS[fmt])
        return {"format": fmt, "bit_depth": depth, "nclx": nclx}


def plane_labels(samples):
    return sorted({PLANE_LABELS[s["format"]] for s in samples})


def check_alpha(args, case, source, encoded, size):
    """Compare both decoders on the output file, outside the measured windows."""
    decode = case.replace("-encode", "-decode")
    with tempfile.TemporaryFile() as pixels, tempfile.TemporaryFile() as actual:
        once(args, decode, encoded, size, pixels)
        rust_once(args, decode, encoded, size, "time", actual)
        require_same(pixels, actual, f"{case} color or alpha reconstruction")
        if args.alpha_plane:
            scores = fidelity.alpha_metrics(source, pixels, size, args.alpha_plane)
        else:
            scores = fidelity.rgba_metrics(source, pixels, size)
        if args.lossless and not scores["exact"]:
            raise RuntimeError(f"{case}: lossless color or alpha changed")
        scores["file_bytes"] = os.fstat(encoded.fileno()).st_size
        return scores


def measure_core(args, case, stream, size, fixture):
    # Verify all bytes outside the measurement processes. The header is
    # emitted only by verify-native and never included in output_bytes.
    encoding = args.compare_rust and case in RUST_ENCODERS
    pixels = pixel_mode(args)
    plane_info = {}
    offset = 0
    with tempfile.TemporaryFile() as decoded:
        reference = fixture
        if pixels not in ("RGB8", "rgba", "alpha-planar", "alpha-borrowed", "alpha-planar-into"):
            with tempfile.TemporaryFile() as rgb, tempfile.TemporaryFile() as actual:
                once(args, case, stream, size, rgb)
                rust_once(args, case, stream, size, "verify-rgb", actual)
                require_same(rgb, actual, f"Rust {case} RGB8")
            if pixels in WIDE_RGB:
                plane_info = verify_planes(args, case, stream, size)
                # Both workers check the actual wide output depth. Preserve
                # the source depth separately, including 8 -> 10 promotion.
                plane_info["output_bit_depth"] = max(10, plane_info["bit_depth"])
                once(args, case, stream, size, decoded, pixels)
            else:
                plane_info = verify_planes(args, case, stream, size, decoded)
                offset = PLANE_HEADER.size
            reference = decoded
        elif reference is None:
            once(args, case, stream, size, decoded)
            reference = decoded
        length = os.fstat(reference.fileno()).st_size - offset
        if not encoding and pixels.startswith("alpha-"):
            fmt = args.alpha_plane
            depth = fidelity.NATIVE_LAYOUT[fmt][0]
            if length != fidelity.raw_size(size, fmt) + size[0]*size[1]*(1 if depth == 8 else 2):
                raise RuntimeError(f"{case}: incomplete color or alpha planes")
            plane_info.update(format=fmt, bit_depth=depth)
        if pixels == "rgba" and not encoding and length != 4*size[0]*size[1]:
            raise RuntimeError(f"{case}: incomplete RGBA8 output")
        buffer_bytes = length if pixels in ("planar-into", "alpha-planar-into") else None
        for mode in CORE:
            with tempfile.TemporaryFile() as output:
                once(args, case, stream, size, output, mode)
                require_same(reference, output, f"{case} {mode} output", offset)
            if args.compare_rust:
                with tempfile.TemporaryFile() as output:
                    rust_once(args, case, stream, size, mode, output, buffer_bytes=buffer_bytes)
                    require_same(reference, output, f"Rust {case} {mode} output", offset)
                    if encoding and mode == "time":
                        # Measure both real files, even though byte identity is
                        # required for this matched, deterministic configuration.
                        if pixels in ("rgba", "alpha-planar"):
                            ref_scores = check_alpha(args, case, stream, reference, size)
                            rust_scores = check_alpha(args, case, stream, output, size)
                        else:
                            ref_scores = fidelity.check(once, args, case, stream, reference, size)
                            rust_scores = fidelity.check(once, args, case, stream, output, size)
                        if ref_scores != rust_scores:
                            raise RuntimeError(f"{case}: inconsistent reconstruction")
        if args.compare_rust and not encoding and pixels == "RGB8":
            plane_info = verify_planes(args, case, stream, size)

    names = ("rgb", "rust") if args.compare_rust else ("rgb",)
    runs = {key: [] for key in names}
    for index in range(-args.warmup, args.runs):
        # Alternate implementation order independently of instrumentation order.
        trials = {key: {} for key in names}
        for mode in (("time", "heap") if index % 2 == 0 else ("heap", "time")):
            for name in (names if index % 2 == 0 else names[::-1]):
                if name == "rust":
                    metrics = rust_once(args, case, stream, size, mode, buffer_bytes=buffer_bytes)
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
            size = load_rgb(raw, path, getattr(args, "rgba", False))
        elif args.raw_input:
            size = args.size
            expected = fidelity.raw_size(size, args.input_format)
            with path.open("rb") as source:
                if os.fstat(source.fileno()).st_size != expected:
                    raise RuntimeError("raw input size does not match dimensions and pixel format")
                shutil.copyfileobj(source, raw)
        elif getattr(args, "alpha_plane", None):
            size = fidelity.alpha_pattern(raw, args.synthetic, args.pattern, args.alpha_plane)
        elif getattr(args, "rgba", False):
            size = rgba_pattern(raw, args.synthetic, args.pattern)
        elif args.input_format != "rgb24":
            size = fidelity.planar_pattern(raw, args.synthetic, args.pattern, args.input_format)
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


def excluded_bytes_label(samples):
    """Only display one deduction when all outputs agree on its size."""
    values = {trial["excluded_output_bytes"] for sample in samples for trial in sample["runs"]}
    return str(values.pop()) if len(values) == 1 else "varies"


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
        working = max(r["working_peak_bytes"] for s in samples for r in s["runs"])
        result.update(core_total_ms=total_ms, core_peak_bytes=peak, core_peak_mib=peak / 2**20,
                      working_peak_bytes=working, working_peak_mib=working / 2**20,
                      target_core_ms=total_ms / 2, target_working_peak_bytes=working * 7 // 10)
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
    base, current = reference["working_peak_bytes"], rust["working_peak_bytes"]
    heap_pass = current <= reference["target_working_peak_bytes"]
    return {
        "speedup": reference["core_total_ms"] / rust["core_total_ms"],
        "peak_reduction_fraction": 1 - current / base if base else None,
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
    workers = list(args.case)
    encoding = args.case[0] in RUST_ENCODERS
    if getattr(args, "alpha_plane", None) or (encoding and getattr(args, "rgba", False)):
        try:
            import numpy as np
        except ImportError:
            raise RuntimeError("alpha comparison requires NumPy") from None
        versions["numpy"] = np.__version__
        if encoding:
            workers.append(args.case[0].replace("-encode", "-decode"))
    elif encoding:
        versions.update(fidelity.dependencies(args.case[0]))
    for case in workers:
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


def report_encoding(args, case, report):
    settings = report["settings"]
    rgb = args.input_format == "rgb24"
    identity = rgb and args.lossless
    depth, layout = (8, int(identity)) if rgb else fidelity.NATIVE_LAYOUT[args.input_format]
    settings.update(input_format=args.input_format, lossless=args.lossless,
                    bit_depth=depth, encode_chroma=("420", "444", "422", "400")[layout],
                    nclx=[1, 13, 0 if identity else 6, 1])
    if rgb:
        verified = ["RGB8", "I444" if identity else "I420"]
        settings["metrics"] = "RGB8 PSNR, area-weighted RGB8 SSIM (8x8 population)"
    else:
        verified = [PLANE_LABELS[args.input_format]]
        settings["pixels"] = args.input_format
        domain = "Y" if layout == 3 else "YUV"
        settings["metrics"] = f"{domain} PSNR, sample-weighted {domain} SSIM (8x8 population)"
    if identity or not rgb:
        # The RGB-to-I420 kernel is unused in these paths.
        report["versions"].pop("rust_color_kernel", None)
    if args.lossless and case == "avif-encode":
        settings["aom_tune"] = "ssim"
    container = case.split("-")[0].upper()
    report["verified"] = [*verified, "NCLX", container, "FFmpeg/" + fidelity.DECODERS[case]]

    # The files must match byte for byte before any trials. Check the
    # independently measured reconstructions and lossless input equality.
    compare_reconstructions(args, case, report)


def compare_reconstructions(args, case, report):
    pairs = [(a["reconstruction"], b["reconstruction"]) for a, b in zip(
        report["measurements"][case], report["rust"]["measurements"][case], strict=True)]
    comparison = report["comparison"][case]
    same_quality = all(a["squared_error"] == b["squared_error"] and a["ssim"] == b["ssim"]
                       for a, b in pairs)
    if args.lossless:
        exact = all(s["exact"] and s["squared_error"] == 0 and s["max_abs_error"] == 0
                    for pair in pairs for s in pair)
        comparison["lossless_pass"] = exact
        same_quality = same_quality and exact
    same_size = all(a["file_bytes"] == b["file_bytes"] for a, b in pairs)
    comparison.update(files_identical=True, quality_pass=same_quality, size_pass=same_size,
                      passed=comparison["passed"] and same_quality and same_size)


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
    if args.raw_input:
        mode = "raw-input"
    elif args.pattern == "noise":
        mode = "synthetic-noise-v1"
    elif args.pattern == "limited":
        mode = "synthetic-limited-bt709-v1"
    commit = revision()
    scope = "libheif-core" if args.core_only else "codec-diagnostic" if args.compare_codecs else "end-to-end"
    if args.compare_rust:
        lane = args.case[0] if len(args.case) == 1 else "decode"
        variant = "in-place" if args.in_place else pixel_mode(args)
        suffix = "" if variant == "RGB8" else "-" + variant
        scope = lane.removesuffix("-decode") + suffix + "-core-comparison"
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
        "tile_threads": 0, "pixels": pixel_mode(args), "encode_chroma": "420",
    }
    if args.in_place or args.planar_into:
        settings["buffer_mode"] = "in-place" if args.in_place else "planar-into"
    if args.core_only:
        settings["heap_metric"] = "working_peak_bytes"
    report = {
        "schema": 3 if args.core_only else 2, "scope": scope,
        "time_utc": now.isoformat(), "benchmark_commit": commit,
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
            del rust["target_core_ms"], rust["target_working_peak_bytes"]
            rust_summary[case] = rust
        report["rust"] = {"summary": rust_summary, "measurements": results["rust"]}
        report["comparison"] = {case: compare_core(summary[case], rust_summary[case]) for case in args.case}
        if args.rgba or args.alpha_plane:
            settings.update(alpha="straight" if not args.corpus else "stored", lossless=args.lossless)
            if args.rgba:
                settings.update(pixels="RGBA8", encode_chroma="444" if args.lossless else "420")
            else:
                depth, sampling = fidelity.NATIVE_LAYOUT[args.alpha_plane]
                settings.update(format=args.alpha_plane, bit_depth=depth, nclx=[1, 13, 6, 1],
                                encode_chroma=("420", "444", "422", "400")[sampling])
            if lane.startswith("heic"):
                settings["x265_alpha_encoder_threads"] = "auto"
            if args.corpus and lane in RUST_DECODERS:
                for key in ("encode_chroma", "lossless", "quality", "x265_alpha_encoder_threads"):
                    settings.pop(key, None)
            report["verified"] = ["RGBA8"] if args.rgba else [args.alpha_plane, "alpha"]
            if lane in RUST_ENCODERS:
                settings.update(input_format=args.alpha_plane or "rgba",
                                metrics="combined and separate color / alpha PSNR and SSIM")
                report["verified"].append(lane.split("-")[0].upper())
                compare_reconstructions(args, lane, report)
        elif lane in RUST_ENCODERS:
            report_encoding(args, lane, report)
        else:
            decoded = [s for case in args.case for s in results["rgb"][case]]
            checks = ["RGB8", *plane_labels(decoded), "NCLX"]
            if args.wide_rgb:
                checks.append(args.wide_rgb)
            report["verified"] = checks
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
        print("Both sides exclude final output payloads from working heap. Total heap includes owned outputs.")
        print(f"{'case':14} {'images':>6} {'core ms':>12} {'working B':>13} {'goal ms':>12}"
              f" {'goal B':>13} {'total heap B':>13} {'excluded B':>13}")
        for case, s in summary.items():
            print(f"{case:14} {s['samples']:6d} {s['core_total_ms']:12.3f} {s['working_peak_bytes']:13d}"
                  f" {s['target_core_ms']:12.3f} {s['target_working_peak_bytes']:13d} {s['core_peak_bytes']:13d}"
                  f" {excluded_bytes_label(report['measurements'][case]):>13}")
    else:
        print(f"{'case':14} {'images':>6} {'total ms':>12} {'p50 ms':>12} {'p95 ms':>12} {'peak MiB':>12}")
        for case, s in summary.items():
            print(f"{case:14} {s['samples']:6d} {s['total_ms']:12.3f} {s['p50_ms']:12.3f}"
                  f" {s['p95_ms']:12.3f} {s['peak_rss_mib']:12.3f}")
    if args.compare_rust:
        for case, rust in report["rust"]["summary"].items():
            fmt = case.split("-")[0].upper()
            print(f"Rust {fmt:9} {rust['samples']:6d} {rust['core_total_ms']:12.3f}"
                  f" {rust['working_peak_bytes']:13d} {'':26} {rust['core_peak_bytes']:13d}"
                  f" {excluded_bytes_label(report['rust']['measurements'][case]):>13}")
        for case, comparison in report["comparison"].items():
            if case in RUST_ENCODERS:
                checked = ", ".join(report["verified"][:-3])
                checks = f"{case.split('-')[0].upper()} files, {checked} and NCLX"
                if args.rgba or args.alpha_plane:
                    checks = f"{fmt} files, color and alpha reconstruction"
                for sample in results["rust"][case]:
                    s = sample["reconstruction"]
                    psnr = "inf" if s["psnr_db"] is None else f"{s['psnr_db']:.4f}"
                    exact = f", exact {'PASS' if s['exact'] else 'MISS'}" if args.lossless else ""
                    print(f"Sample {sample['sample']} both {s['file_bytes']} B, "
                          f"{settings['pixels']} PSNR {psnr} dB, SSIM {s['ssim']:.6f}{exact}")
            else:
                checks = ", ".join(report["verified"])
            reduction = comparison["peak_reduction_fraction"]
            percent = f"{reduction:.4%}" if reduction is not None else "n/a (zero baseline)"
            print(f"{case} {checks} identical. Speedup {comparison['speedup']:.3f}x, "
                  f"working peak reduction {percent}. "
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
