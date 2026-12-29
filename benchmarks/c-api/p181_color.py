#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Compare conversion.cc All conversions with the public Rust pixel converter."""
import argparse
import csv
from hashlib import sha256
from itertools import product
import os
import platform
from pathlib import Path
import shlex
import subprocess

ROOT = Path(__file__).resolve().parents[2]


def load_source(source, build, sharp):
    tests = build / "tests"
    flags = tests / "CMakeFiles/conversion.dir/flags.make"
    opts = [v for line in flags.read_text().splitlines()
            if line.startswith(("CXX_DEFINES =", "CXX_INCLUDES ="))
            for v in shlex.split(line.split("=", 1)[1])]
    text = (source / "tests/conversion.cc").read_text()
    if sha256(text.encode()).hexdigest() != "1f2e578dd33a84ca8e140bd05d8bd8835bd2a6829769203d2529c29e02d82ef8":
        raise ValueError("Expected v1.23.7 tests/conversion.cc")
    if ("WITH_LIBSHARPYUV:BOOL=" + ("ON" if sharp else "OFF")) not in (build / "CMakeCache.txt").read_text().splitlines():
        raise ValueError("Wrong libsharpyuv reference build")
    return text, opts


def build_oracle(source, build, work, sharp, text, opts):
    tests = build / "tests"
    copy = work / "conversion.cc"
    copy.write_text(text)
    exe = work / "original"
    lib = build / "libheif"
    subprocess.run([os.getenv("CXX", "c++"), "-std=c++20", "-O1", "-DNDEBUG", *opts,
                    "-I", source / "tests", copy, tests / "libtestframework.a",
                    lib / "libheif.so.1", "-o", exe], check=True)
    env = dict(os.environ, LD_LIBRARY_PATH=f"{lib}:{os.getenv('LD_LIBRARY_PATH', '')}")
    linked = subprocess.check_output(["ldd", exe], env=env, text=True)
    if f"libheif.so.1 => {lib}/libheif.so.1 " not in linked:
        raise ValueError("Unexpected libheif provider")
    # Other linked codecs may load libsharpyuv transitively. Check the
    # reference operator itself, independent of other shared libraries.
    flags = (lib / "CMakeFiles/heif.dir/flags.make").read_text()
    if ("-DHAVE_LIBSHARPYUV=1" in flags) != sharp:
        raise ValueError("Unexpected SharpYUV linkage")
    return exe, env


def oracle(source, build, work, sharp=False):
    text, opts = load_source(source, build, sharp)
    report = Path(__file__).with_suffix(".inc").read_text()
    for old, new in [
        ("void TestConversion(", report + "\nvoid TestConversion("),
        ("if (!supported) return;", """if (!supported) {
    record_conversion(options, input_state, target_state, nullptr);
    return;
  }"""),
        ("auto out_image_result = pipeline.convert_image(in_image, nullptr);",
         "if (pattern) fill_pattern(input_state, in_image.get());\n  "
         "auto out_image_result = pipeline.convert_image(in_image, nullptr);"),
        ("// Convert back in the other direction (if supported).",
         "record_conversion(options, input_state, target_state, out_image.get()); if (pattern) return;")
    ]:
        if text.count(old) != 1:
            raise ValueError(f"Unexpected conversion.cc: {old}")
        text = text.replace(old, new)
    exe, env = build_oracle(source, build, work, sharp, text, opts)
    for pattern in ("", "gradient", "line"):
        dest = work / pattern
        dest.mkdir(exist_ok=True)
        env.pop("P19_PATTERN", None)
        if pattern:
            env["P19_PATTERN"] = pattern
        subprocess.run([exe, "All conversions", "--rng-seed", "135", "-r", "compact"],
                       cwd=dest, env=env, check=True)


def events(path):
    def state(s):
        return tuple(map(int, s.split(":")))

    result = {}
    with path.open() as stream:
        for strict, down, up, source, target, *out in csv.reader(stream):
            key = (int(strict), int(down), int(up), state(source), state(target))
            if key in result or not out:
                raise ValueError(f"Duplicate or incomplete result: {key}")
            result[key] = tuple(map(int, out)) if out[0].isdigit() else out[0]
    if len(result) != 74 * 74 * 7:
        raise ValueError(f"Wrong event count in {path}")
    return result


def reason(strict, down, up, src, dst, sharp=False):
    # Check restrictions independently of the Rust match arms. The original
    # pipeline gives only a boolean for these unsupported routes.
    if dst[0] == 2 and src[0] != 2:
        return "MonochromeTarget"
    direct = src[:2] == dst[:2] and src[4:] == dst[4:]
    if not direct and strict:
        if src[1] in (1, 2) and src[4] == 0 and up == 2:
            return "Upsampling"
        enabled = sharp and dst[1] == 1 and dst[4] != 0
        if dst[1] in (1, 2) and ((down == 3 and not enabled) or (down == 2 and dst[4] == 0)):
            return "Downsampling"
    return None


def compare(work, sharp=False):
    original, rust = (events(work / f"{name}.csv") for name in ("original", "rust"))
    states = sorted({src for *_, src, dst in original})
    if len(states) != 74 or original.keys() != rust.keys():
        raise ValueError("State inventory mismatch")
    for strict, down, up in [(0, 1, 1), *product([1], [1, 2, 3], [1, 2])]:
        row = dict(strict=strict, down=down, up=up, pairs=0, original=0, rust=0, exact=0,
                   max8=0, max12=0, alpha_delta=0, mono_alpha=0, sampled_alpha=0,
                   MonochromeTarget=0, Upsampling=0, Downsampling=0, roundtrips=0)
        digest = sha256()
        for src, dst in product(states, repeat=2):
            key = (strict, down, up, src, dst)
            ref, got = original[key], rust[key]
            digest.update(f"{key} {ref} {got}\n".encode())
            row["pairs"] += 1
            rejection = reason(*key, sharp)
            if rejection:
                if got != rejection or ref != "unsupported":
                    raise ValueError((key, ref, got, rejection))
                row[rejection] += 1
                continue
            if not isinstance(got, tuple) or len(got) != (1 if dst[0] == 2 else 3) + dst[2]:
                raise ValueError((key, got))
            row["rust"] += 1
            reverse = (strict, down, up, dst, src)
            row["roundtrips"] += isinstance(rust[reverse], tuple)
            if ref == "unsupported":
                if not (src[0] == dst[0] and src[1] == dst[1] in (0, 1, 2)
                        and src[4:] == dst[4:] and not src[2] and dst[2]):
                    raise ValueError(f"Unexpected additional route: {key}")
                # Alpha extensions must preserve every colour code after
                # depth conversion. Compare against the reference without A.
                no_alpha = (*dst[:2], 0, *dst[3:])
                base = original[strict, down, up, src, no_alpha]
                if got[:-1] != base or got[-1] != (1 << dst[3]) - 1:
                    raise ValueError((key, base, got))
                row["mono_alpha" if dst[0] == 2 else "sampled_alpha"] += 1
                continue
            if len(ref) != len(got):
                raise ValueError((key, ref, got))
            row["original"] += 1
            row["exact"] += ref == got
            if dst[2]:
                row["alpha_delta"] = max(row["alpha_delta"], abs(ref[-1] - got[-1]))
            depth = dst[3]
            delta = max(abs(a - b) for a, b in zip(ref, got))
            row[f"max{depth}"] = max(row[f"max{depth}"], delta)
            if delta:
                raise ValueError((key, ref, got))
        yield {**row, "sha256": digest.hexdigest()}


def main():
    parser = argparse.ArgumentParser()
    for arg in ("source", "build", "work"):
        parser.add_argument("--" + arg, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--sharp", action="store_true")
    parser.add_argument("--native-arm", action="store_true",
                        help="additional ARM64 compiler-default rounding diagnostic")
    parser.add_argument("--check", action="store_true", help="compare with docs/p19")
    args = parser.parse_args()
    work = args.work
    work.mkdir(parents=True, exist_ok=True)
    disabled = set(filter(None, os.getenv("HEIF_RS_DISABLED", "").split(",")))
    if args.sharp:
        if "sharpyuv" in disabled:
            raise ValueError("--sharp conflicts with HEIF_RS_DISABLED=sharpyuv")
    else:
        disabled.add("sharpyuv")
    if args.native_arm and (platform.machine() != "aarch64" or
                            "-ffp-contract=off" in (args.build / "libheif/CMakeFiles/heif.dir/flags.make").read_text()):
        raise ValueError("Use the compiler-default ARM64 build for --native-arm")
    oracle(args.source, args.build, work, args.sharp)
    for pattern in ("", "gradient", "line"):
        env = dict(os.environ, P181_COLOR_EVENTS=str(work / pattern / "rust.csv"))
        env["HEIF_RS_DISABLED"] = ",".join(sorted(disabled))
        env.pop("P19_PATTERN", None)
        env.pop("P19_OPAQUE_EVENTS", None)
        if pattern:
            env["P19_PATTERN"] = pattern
            env["P19_OPAQUE_EVENTS"] = str(work / pattern / "opaque.csv")
        subprocess.run(["cargo", "test", "--locked", "-p", "heif-pixels", "--test", "color_state"],
                       cwd=ROOT, env=env, check=True)
    suffix = "-sharp" if args.sharp else ""
    save(work / f"color{suffix}.csv", list(compare(work, args.sharp)), args.check)
    from p191_patterns import patterns
    variant = "-native-arm" if args.native_arm else ""
    save(work / f"patterns{variant}{suffix}.csv", list(patterns(work, args.native_arm)), args.check)


def save(output, rows, check):
    with output.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    if check and output.read_bytes() != (ROOT / "docs/p19" / output.name).read_bytes():
        raise ValueError(f"Review changed results in {output}")
    print(output)


if __name__ == "__main__":
    main()
