#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Trace one failed assertion per public Catch2 case to its libheif 1.23.7 source.

Run after p142_cases.py with both the base and plugin panels. Replaying a
subset in the same work directory updates XML only for those suites. Use the
combined reports to select the suite and the corresponding XML directory.
"""
import argparse
from collections import Counter
import csv
from pathlib import Path
import xml.etree.ElementTree as ET

from compare import require

# Suites whose reviewed failures all reached the same stage. Other suites
# must be split by the actual expression and/or line, not the test name.
READ = {
    "entity_groups", "zero_length_memcpy", "grid_tile_missing", "iden_declared_size",
    "inband_coded_size_limit", "jpeg2000_openjpeg_grid_limit", "overlay_amplification",
    "transformation_amplification", "sequence_timing_overflow", "sequence_raw_sample_errors",
    "sequence_short_aux_info", "sequence_no_decoder_output", "sequence_urim_missing_uri",
    "sequence_nonvisual_sample_entry", "sequence_stsc_lookup", "uncompressed_sequence_tiles",
    "uncompressed_tile_range_overflow",
}
PLUGIN_ENCODE = {
    "jpeg2000_signed_components", "derived_images_shared_input_threads", "sequence_vvc_decoder_latency",
    "ffmpeg_decode_bitdepth", "encode_htj2k", "encode_jpeg2000",
}
DECODE = {
    "alpha_composite_decode", "uncompressed_decode", "uncompressed_decode_rgb",
    "uncompressed_decode_rgb16", "uncompressed_decode_ycbcr420", "uncompressed_decode_ycbcr422",
    "uncompressed_grid_wide_alpha", "uncompressed_bayer_depth_conversion",
}


def category(suite, line, test, result):
    if suite == "sequence_no_decoder_output" and line in {302, 360, 391, 416, 442, 478, 511}:
        return "hevc-description"
    if ".subcode" in test:
        return "subcode"
    if "heif_error_Invalid_input" in test or "heif_error_Memory_allocation_error" in test:
        return "accepted" if result.startswith("0 == ") else "error-code"
    if test.startswith("stride =="):
        return "stride"
    if "bytes_read" in test:
        return "reader-count"
    if suite in READ:
        return "read"
    if suite in DECODE:
        return "decode"
    if suite in PLUGIN_ENCODE:
        return "plugin-encode"
    if suite == "sequence_vfr_durations" and line == 190:
        return "fixture-moov"
    if suite == "parallel_grid_deadlock":
        return "read" if line in (421, 456) else "item-result"
    if suite == "alpha_cycle_deadlock":
        return "item-result"
    if suite == "overlay_offsets":
        return "overlay-write" if line == 498 else "read"
    if suite == "tiling_combined_images":
        return "tiling-query" if line == 716 else "read"
    if suite == "region":
        return "mask-encode"
    if suite == "uncompressed_mixed_rgb_depth_to_sdr":
        return "sdr-depth"
    if suite == "uncompressed_encode":
        return "accepted" if line == 1192 else "unci-create"
    raise ValueError(f"unreviewed first failure: {suite} at {line}")


def rows(args):
    records = {}
    for path, directory in [(args.base, args.work), (args.conditional, args.plugin_work or args.work)]:
        with path.open() as stream:
            for row in csv.DictReader(stream):
                key = row["source"]
                require(path == args.base or key in records, key)
                records[key] = (row, directory)
    for source, (row, work) in records.items():
        require(row["original"] == "pass" and row["rust"] in ("pass", "fail"), source)
        if row["rust"] == "pass":
            continue
        suite = row["suite"]
        report = ET.parse(work / "candidate" / suite / "cases.xml")
        case, = (c for c in report.findall("TestCase") if c.get("name") == row["case"])
        require(f"tests/{suite}.cc#L{case.get('line')}" == source, source)
        require(case.find("OverallResult").get("success") == "false", source)
        expr = next(x for x in case.iter("Expression") if x.get("success") == "false")
        filename = Path(expr.attrib["filename"]).name
        line = int(expr.attrib["line"])
        target = f"{filename}#L{line}"
        local = str(line) if filename == f"{suite}.cc" else target
        require(local in row["rust_lines"].split(), source)
        code = (args.source / "tests" / filename).read_text().splitlines()
        require(expr.attrib["type"] in code[line - 1], target)
        test, observed = (" ".join(expr.findtext(k).split()) for k in ("Original", "Expanded"))
        yield [suite, source, category(suite, line, test, observed), "tests/" + target, test, observed]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("base", "conditional", "work", "source", "output"):
        parser.add_argument("--" + field, type=Path, required=True)
    parser.add_argument("--plugin-work", type=Path, help="if conditionals were run in a separate directory")
    parser.add_argument("--check", type=Path)
    args = parser.parse_args()
    require(not args.check or args.output.resolve() != args.check.resolve(), "would overwrite baseline")
    results = list(rows(args))
    with args.output.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow("suite source category first_failure expression observed".split())
        writer.writerows(results)
    print(len(results), "cases in", len({row[0] for row in results}), "suites")
    print(dict(Counter(row[2] for row in results)))
    if args.check:
        require(args.output.read_bytes() == args.check.read_bytes(), f"first failures changed, inspect {args.output}")
