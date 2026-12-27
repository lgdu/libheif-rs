#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Collect exact, named Rust tests and run independent C boundary probes."""
import argparse
import csv
import os
from pathlib import Path
import platform
import subprocess
import tempfile

CASES = {
    "fragment": ["no_fallback_for_fragmented_edited_or_ambiguous_tracks"],
    "audio": ["export::" + name for name in (
        "audio_clip_offsets_include_encoder_priming_only_once", "audio_edit_validation_is_atomic",
        "audio_description_switch_survives_rechunking", "unsupported_audio_is_not_silently_removed",
        "independent_audio_stays_on_its_own_clock_and_is_not_looped")],
    "camera": ["camera_projection_keeps_skew_and_inverts_crop_in_association_order",
               "relationships::stereo_camera_uuid_properties_roundtrip_and_replace",
               "relationships::movie_collection_preserves_calibrations_and_relationships",
               "export::timed_calibration_lookup_and_capped_export_use_edited_frame_clock",
               "nonlinear_disparity_matches_whole_lut_for_four_depths"],
    "sequence": ["config_is_sent_on_nonzero_restarts_and_long_loops_do_not_expand",
                 "delayed_color_drains_short_edits_and_seeks_with_both_auxiliaries",
                 "predictive_pictures_vfr_prefix_widths_and_terminal_drain"] + [
        prefix + name for prefix in ("native::sequence::codec::work::tests::", "sequence::work::tests::")
        for name in ("bounded_repeated_submissions_and_delayed_output", "one_non_displayed_packet_per_picture",
                     "persistent_non_output_exhausts_work", "extra_output_does_not_grant_credit")],
}


def rust_tests(args):
    log = args.log.read_text().splitlines()
    if any("FAILED" in line for line in log):
        raise ValueError("workspace contains failed tests")
    for group, names in CASES.items():
        for name in names:
            if log.count(f"test {name} ... ok") != 1:
                raise ValueError(name)
            yield group, name, "", "rust", "ok"


def probe(args, d):
    if args.extra.samefile(args.rust):
        raise ValueError("need distinct upstream and Rust libraries")
    if args.log:
        yield from rust_tests(args)
    exe = d / "client"
    subprocess.run([os.getenv("CC", "cc"), "-std=c11", "-fPIC", "-Wall", "-Wextra", "-Werror",
                    "-O2", f"-I{args.prefix}/include", Path(__file__).with_suffix(".c"),
                    f"-L{args.prefix}/lib", "-lheif", "-ldl", "-o", exe], check=True)

    def invoke(lib, op, fmt, path):
        env = dict(os.environ, LD_LIBRARY_PATH=f"{lib.parent}:{os.getenv('LD_LIBRARY_PATH', '')}")
        return subprocess.check_output([exe, lib, op, fmt, path], env=env, text=True, timeout=45)

    libs = {"original": args.extra.absolute(), "rust": args.rust.absolute()}
    groups = {"sensor": "sensor", "delay": "plugin", "metadata": "sequence"}
    for fmt in ("sequence", "heic", "avif", "unci"):
        expected = ["metadata-1024"] if fmt == "sequence" else [f"sensor-{fmt}"]
        if fmt == "avif":
            expected.extend(["delay-48", "delay-49", "delay-50"])
        baseline = None
        for writer, enc in libs.items():
            path = d / f"{writer}.{fmt}"
            invoke(enc, "write", fmt, path)
            for reader, dec in libs.items():
                lines = invoke(dec, "read", fmt, path).splitlines()
                if [line.partition(",")[0] for line in lines] != expected:
                    raise ValueError((writer, reader, lines))
                if baseline is None:
                    baseline = lines
                elif lines != baseline:
                    raise ValueError((writer, reader, baseline, lines))
                for line in lines:
                    name, value = line.split(",", 1)
                    yield groups[name.partition("-")[0]], name, writer, reader, value


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, help="workspace.log from tools/compatibility/conditional.sh")
    for key in ("prefix", "extra", "rust", "output"):
        parser.add_argument("--" + key, type=Path, required=True)
    opts = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        rows = list(probe(opts, Path(tmp)))
    with opts.output.open("w", newline="") as f:
        out = csv.writer(f, lineterminator="\n")
        out.writerow(["arch", "group", "case", "writer", "reader_or_test", "observation"])
        for row in rows:
            out.writerow([platform.machine(), *row])
