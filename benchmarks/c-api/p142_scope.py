#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check every test translation unit behind libheif's full-visibility gate.

Reuse Catch2 objects from p142_cases.py and an upstream CMake build configured
with WITH_REDUCED_VISIBILITY=OFF. A C++-internal test may contain public calls.
The entire unmodified test still has to link before it can test the Rust ABI.
"""
import argparse
from collections import Counter
import csv
import os
import re
from pathlib import Path
import shlex
import subprocess
import xml.etree.ElementTree as ET

from compare import require
from upstream_cases import replay

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "docs"

# Nearby test coverage where there is no verified per-assertion port.
# These references are leads, never a reason to promote the matrix.
RELATED = {
    "add_channel_checks": "crates/heif-capi/src/image.rs",
    "av1_coded_size": "crates/heif-core/src/av1.rs crates/heif-avif/tests/inband_size.rs",
    "bitstream_tests": "crates/heif-core/tests/items.rs",
    "box_dump_limit": "benchmarks/c-api/p138.c",
    "box_equals": "crates/heif-core/tests/pair/collection.rs",
    "clap_zero_size": "crates/heif-core/tests/pair/transforms.rs",
    "conversion": "crates/heif-pixels/tests/sampling.rs",
    "conversion_operator_contract": "benchmarks/c-api/options.c",
    "crop_plane_checks": "crates/heif-pixels/tests/region.rs",
    "decompression_bomb": "crates/heif-core/tests/pair/annotations.rs",
    "duplicate_alpha_channel": "crates/heif-pixels/src/overlay/tests.rs",
    "exception_guard": "crates/heif-capi/src/lib.rs",
    "extend_to_size_checks": "benchmarks/c-api/areas.c",
    "extract_area_plane_checks": "crates/heif-pixels/tests/region.rs",
    "file_layout": "crates/heif-core/tests/file_type.rs benchmarks/c-api/limits.c",
    "fill_channel": "benchmarks/c-api/areas.c",
    "fraction": "crates/heif-core/tests/pair/transforms.rs",
    "hevc_brands": "benchmarks/c-api/brands.c crates/heif-heic/tests/encode.rs",
    "hevc_sps": "crates/heif-heic/tests/inband_size.rs",
    "id_creator": "crates/heif-core/tests/pair/annotations.rs",
    "idat": "crates/heif-core/tests/items.rs",
    "image_description_metadata": "crates/heif-core/tests/capture_display.rs",
    "mini_box": "crates/heif-capi/src/limits.rs docs/p142-cases.csv",
    "nal_split": "benchmarks/c-api/p141d_nal.c",
    "omaf_boxes": "crates/heif-core/tests/pair/annotations.rs",
    "overlay_spec_parse": "crates/heif-core/tests/items/overlay.rs",
    "pixelimage_overlay": "crates/heif-pixels/src/overlay/tests.rs",
    "plane_layout": "crates/heif-capi/src/image.rs",
    "read_color_profile_properties": "benchmarks/c-api/metadata.c",
    "rotate_planes": "crates/heif-core/tests/pair/transforms.rs",
    "scale_plane_checks": "crates/heif-pixels/tests/scale.rs",
}


def names(path, defined):
    flags = ["-D", "--defined-only"] if defined else ["--undefined-only"]
    text = subprocess.check_output(["nm", *flags, path], text=True)
    return {line.split()[-1].split("@")[0] for line in text.splitlines() if line.strip()}


def dependency(lib, public, obj):
    refs = names(obj, False)
    missing = sorted((refs & lib) - public)
    if not missing:
        return ""
    readable = subprocess.check_output(["c++filt", *missing], text=True).splitlines()
    # Report a concrete direct dependency, preferably one specific to the
    # operation. The object, not the text of the individual test, owns it.
    hints = ("find_max_av1_frame_size_in_stream(", "Box_mini::", "::crop(", "check_plane_layout(", "::fill_channel(", "transfer_channel_from_image_as(",
             "extract_image_area(", "extend_to_size_with_zero(", "scale_nearest_neighbor(",
             "::rotate_ccw(", "::overlay(", "get_crop(", "Box::equal(", "get_max_coded_image_size(",
             "JPEG2000MainHeader::", "parse_sps_for_", "Box::read(", "HeifPixelImage::", "BitReader::")
    def rank(s):
        index = next((i for i, hint in enumerate(hints) if hint in s), len(hints))
        return (s.startswith(("vtable", "typeinfo", "std::", "Error::")), index, len(s), s)
    return min(readable, key=rank).split("(")[0]


def result(work, suite, filename="cases.xml"):
    xml = ET.parse(work / "original" / suite / filename)
    cases = {}
    for case in xml.findall("TestCase"):
        end = case.find("OverallResult")
        cases[case.attrib["line"]] = ("skip" if int(end.attrib["skips"]) else
                                     "pass" if end.attrib["success"] == "true" else "fail")
    return cases


def build_test(args, suite, provider, suffix=""):
    obj = args.work / (suite + suffix + ".o")
    exe = args.work / (suite + suffix)
    compiler = os.getenv("CXX", "c++")
    directory = args.build / "tests/CMakeFiles" / (suite + ".dir")
    cached = directory / (suite + ".cc.o")
    if not obj.exists() and cached.exists() and not suffix:
        obj.symlink_to(cached)
    if not args.report_only and not obj.is_symlink():
        flags = (directory / "flags.make").read_text().splitlines()
        opts = [v for line in flags if line.startswith(("CXX_DEFINES =", "CXX_INCLUDES ="))
                for v in shlex.split(line.split("=", 1)[1])]
        if suffix == "-sharp":
            opts.append("-DHAVE_LIBSHARPYUV=1")
        subprocess.run([compiler, "-g0", "-O0", "-std=c++20", "-DNDEBUG", *opts, "-c",
                        args.source / "tests" / (suite + ".cc"), "-o", obj], check=True)
    example = dependency(args.exports, args.public, obj)
    # Fail closed if a previously internal test starts using only public
    # imports. It should be moved to p142_cases.py for a paired replay.
    require(example, f"{suite}: inspect new public ABI candidate")
    if not args.report_only:
        framework = [args.framework / (s + ".o") for s in ("catch_amalgamated.cpp", "config.cc", "test_utils.cc")]
        command = [compiler, obj, *framework]
        rust = subprocess.run([*command, args.rust, "-o", exe], capture_output=True)
        require(rust.returncode != 0 and b"undefined reference" in rust.stderr,
                (suite, example, rust.stderr[:400]))
        subprocess.run([*command, provider, "-o", exe], check=True)
    return exe, example


def extra_conversion(args, exe, lib, selector, filename, line):
    if not args.report_only:
        cwd = args.work / "original" / "conversion"
        env = dict(os.environ, LD_LIBRARY_PATH=f"{lib.parent}:{os.getenv('LD_LIBRARY_PATH', '')}",
                   LD_BIND_NOW="1")
        link = subprocess.check_output(["ldd", exe], env=env, text=True)
        match = re.search(r"libheif.so.1 => (\S+)", link)
        require(match and lib.samefile(match[1]), "unexpected conversion provider")
        subprocess.run([exe, selector, "-r", "xml", "--rng-seed", "135", "-o", filename],
                       cwd=cwd, env=env, timeout=240, check=True)
    explicit = result(args.work, "conversion", filename)
    require(set(explicit) == {line}, f"check conversion.cc#{line}")
    return explicit


def run(args, suite):
    exe, example = build_test(args, suite, args.original)
    if not args.report_only:
        replay(args.work, suite, args.original, "original")
    rows = result(args.work, suite)
    if suite == "conversion" and args.large_memory:
        rows.update(extra_conversion(args, exe, args.original, "[large-memory]", "large-memory.xml", "1343"))
    if suite == "conversion" and args.sharp:
        require("661" not in rows, "SharpYUV already enabled in the main test")
        sharp, _ = build_test(args, suite, args.sharp, "-sharp")
        selector = "Sharp yuv refuses sample values above the bit depth"
        rows.update(extra_conversion(args, sharp, args.sharp, selector, "sharp.xml", "661"))
    return example, rows


def panel(args):
    args.work.mkdir(parents=True, exist_ok=True)
    plugins = args.work / "empty"
    plugins.mkdir(exist_ok=True)
    require(not any(plugins.iterdir()), "expected an empty plugin directory")
    os.environ["LC_ALL"] = "C"
    os.environ["LIBHEIF_PLUGIN_PATH"] = str(plugins)
    args.exports, args.public = names(args.original, True), names(args.rust, True)
    with (DOCS / "p142-cases.csv").open() as stream:
        direct = {r["suite"] for r in csv.DictReader(stream)}
    with (DOCS / "compatibility/test-targets.csv").open() as stream:
        targets = {r[2]: r[3] for r in csv.reader(stream) if r[0] == "CTest" and r[2] not in direct}
    with (DOCS / "compatibility/test-cases.csv").open() as stream:
        cases = [r for r in csv.reader(stream) if r[0] == "Catch2" and r[1] in targets]
    require(len(targets) == 41 and len(cases) == 243, "revisit the 1.23.7 inventory")
    rows = []
    for suite, gate in targets.items():
        require("WITH_REDUCED_VISIBILITY" in gate, suite)
        symbol, original = run(args, suite)
        for _, name, case, _, port, _, _, evidence, _, source in cases:
            if name != suite:
                continue
            line = source.split("#L")[1]
            status = original.get(line)
            if status is None:
                status = {"tests/conversion.cc#L661": "requires-libsharpyuv",
                          "tests/conversion.cc#L1343": "hidden-large-memory"}[source]
            evidence = " ".join(p for p in evidence.split()
                                if p not in {"docs/p142-scope.csv", "benchmarks/c-api/p142_scope.py"})
            coverage = evidence if port == "已移植" else RELATED.get(name, evidence)
            for path in coverage.split():
                require((ROOT / path).is_file(), path)
            rows.append([name, case, source, gate, status, "private-cpp", symbol, port, coverage])
    with args.output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow("suite case source cmake original abi missing_symbol port related_evidence".split())
        writer.writerows(rows)
    print(len(rows), "declarations", dict(Counter((r[4], r[5]) for r in rows)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("work", "build", "source", "framework", "original", "rust", "output"):
        parser.add_argument("--" + key, type=lambda s: Path(s).absolute(), required=True)
    parser.add_argument("--sharp", type=lambda s: Path(s).absolute(),
                        help="extra full-visibility libheif.so.1 built with libsharpyuv (conversion.cc#L661)")
    parser.add_argument("--large-memory", action="store_true", help="run the hidden ~5 GB conversion test")
    parser.add_argument("--report-only", action="store_true", help="use existing .o and Catch2 XML from --work")
    panel(parser.parse_args())
