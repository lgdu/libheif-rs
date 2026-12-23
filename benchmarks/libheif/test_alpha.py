# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synthetic color + auxiliary alpha. No real files or performance thresholds."""
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO
import json
import math
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import fidelity
import p7
import run


class AlphaProtocol(unittest.TestCase):
    def test_distinct_synthetic_suites_and_output_lifetimes(self):
        for hd, count in ((False, 56), (True, 12)):
            jobs = list(p7.cases(hd))
            self.assertEqual(len(jobs), count)
            self.assertEqual(len(set(jobs)), count)
            self.assertEqual({job[0] for job in jobs}, set(run.CASES))
            for case, fmt, size, pattern, lossless, pixels in jobs:
                self.assertEqual(hd, size == "1920x1080")
                if hd:
                    self.assertEqual((pattern, lossless), ("gradient", False))
                if fmt == "rgba":
                    self.assertEqual(pixels, "RGBA8")
                elif case in run.RUST_ENCODERS:
                    self.assertEqual(pixels, "alpha-planar")
                else:
                    self.assertEqual({j[-1] for j in jobs if j[:-1] == (case, fmt, size, pattern, lossless)},
                                     {"alpha-planar", "alpha-planar-into", "alpha-borrowed"})

    def test_csv_row_separates_working_heap_from_output_and_reuse_capacity(self):
        case = "avif-decode"
        fmt, pixels = "yuv420p10le", "alpha-planar-into"
        job = (case, fmt, "640x360", "gradient", False, pixels)
        size = 640 * 360 * 5
        baseline = {"core_total_ms": 2, "core_peak_bytes": size + 100, "working_peak_bytes": 200,
                    "target_core_ms": 1, "target_working_peak_bytes": 140}
        rust = {"core_total_ms": 1, "core_peak_bytes": 160, "working_peak_bytes": 160}
        reuse = {"caller_buffer_bytes": size, "buffer_setup_ns": 100, "core_ns": 1_000_000,
                 "excluded_output_bytes": 0}
        report = {
            "schema": 3, "benchmark_commit": "test", "warnings": [],
            "settings": dict(pixels=pixels, format=fmt, lossless=False, alpha="straight"),
            "summary": {case: baseline},
            "measurements": {case: [{"runs": [{"excluded_output_bytes": size}]}]},
            "rust": {"summary": {case: rust}, "measurements": {case: [{"runs": [reuse]}]}},
            "comparison": {case: run.compare_core(baseline, rust)},
        }

        def write_report(command, check):
            self.assertTrue(check)
            command[command.index("--output") + 1].write_text(json.dumps(report))

        with tempfile.TemporaryDirectory() as folder, redirect_stdout(StringIO()), \
                patch.object(p7.subprocess, "run", side_effect=write_report):
            row = p7.measure(job, Path(folder), 1, None)
        self.assertEqual((row["reference_peak_bytes"], row["rust_peak_bytes"]), (size + 100, 160))
        self.assertEqual((row["reference_working_peak_bytes"], row["rust_working_peak_bytes"]), (200, 160))
        self.assertEqual((row["reference_excluded_output_bytes"], row["rust_excluded_output_bytes"]), (size, 0))
        self.assertEqual((row["target_working_peak_bytes"], row["caller_buffer_bytes"]), (140, size))
        self.assertAlmostEqual(row["peak_reduction_fraction"], 0.2)
        self.assertFalse(row["heap_pass"])

    def test_reject_incompatible_options(self):
        synthetic = ["--synthetic", "65x67"]
        decode = ["--compare-rust", "--case", "avif-decode"]
        encode = ["--compare-rust", "--case", "heic-encode"]
        native = ["--alpha-plane", "yuv420p10le"]
        invalid = [
            synthetic + native + encode + ["--borrowed"],
            synthetic + native + encode + ["--planar-into"],
            synthetic + native + decode + ["--borrowed", "--planar-into"],
            synthetic + native + decode + ["--rgba"],
            synthetic + decode + ["--rgba", "--borrowed"],
            synthetic + decode + ["--rgba", "--planar-into"],
            ["--corpus", ".", "--rgba", *encode],
            ["--corpus", ".", "--rgba", *decode, "--quality", "80"],
            ["--corpus", ".", "--rgba", *decode, "--lossless"],
            ["--corpus", ".", *native, *decode],
            ["--rgb-dir", ".", *native, *encode],
        ]
        for mode in (native, ["--rgba"]):
            invalid.extend([synthetic + mode + ["--compare-rust"],
                            synthetic + mode + ["--case", "avif-decode"]])
            for conflict in (["--case", "heic-decode"], ["--threads", "2"],
                             ["--pattern", "limited"], ["--input-format", "gray"],
                             ["--wide-rgb", "rgba-le"], ["--planar"]):
                invalid.append(synthetic + decode + mode + conflict)
        for options in invalid:
            with self.subTest(options=options), patch.object(sys, "argv", ["run.py", *options]), \
                    redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                run.arguments()
            self.assertEqual(error.exception.code, 2)

    def test_separate_alpha_scores_include_low_bits_and_odd_edges(self):
        # 3x3 4:2:0 has 9 + 4 + 4 color samples and 9 full-resolution alpha samples.
        for fmt, color, peak, count in (("rgba", "rgb", 255, 36),
                                        ("yuv420p10le", "color", 1023, 26),
                                        ("yuv420p12le", "color", 4095, 26)):
            step = 1 if fmt == "rgba" else 2
            source = bytes(count * step)

            def score(data):
                args = BytesIO(source), BytesIO(data), (3, 3)
                if fmt == "rgba":
                    return fidelity.rgba_metrics(*args)
                return fidelity.alpha_metrics(*args, fmt)

            for offset, changed, unchanged in ((0, color, "alpha"), (-step, "alpha", color)):
                with self.subTest(fmt=fmt, offset=offset):
                    damaged = bytearray(source)
                    damaged[offset] = 1
                    scores = score(damaged)
                    self.assertEqual(scores["squared_error"], 1)
                    self.assertEqual(scores[changed]["max_abs_error"], 1)
                    self.assertLess(scores[changed]["ssim"], 1)
                    self.assertTrue(scores[unchanged]["exact"])
                    self.assertIsNone(scores[unchanged]["psnr_db"])
                    self.assertAlmostEqual(scores["psnr_db"], 10 * math.log10(peak**2 * count))
                    n = 9 if changed == "alpha" else count - 9
                    self.assertAlmostEqual(scores[changed]["psnr_db"], 10 * math.log10(peak**2 * n))
            for invalid in (source[:-step], source + bytes(step)):
                with self.subTest(fmt=fmt, length=len(invalid)), self.assertRaises(RuntimeError):
                    score(invalid)


@unittest.skipUnless(all(p.is_file() for p in (run.WORKER, *run.CORE.values(), *run.RUST_WORKERS.values())),
                     "build the original and Rust comparison workers")
class AlphaComparison(unittest.TestCase):
    def compare(self, case, *options):
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "report.json"
            argv = ["run.py", "--compare-rust", "--case", case, "--runs", "1", "--warmup", "0",
                    "--output", str(output), *options]
            with patch.object(sys, "argv", argv), redirect_stdout(StringIO()):
                run.main()
            report = json.loads(output.read_text())
        self.assertEqual(report["schema"], 3)
        samples = []
        for impl in (report, report["rust"]):
            sample, = impl["measurements"][case]
            trial, = sample["runs"]
            self.assertEqual(trial["operation_ns"],
                             trial["core_ns"] + trial["native_ns"] + trial["caller_ns"])
            self.assertGreater(trial["native_calls"], 1)
            self.assertGreater(trial["native_ns"], 0)
            self.assertEqual(impl["summary"][case]["core_peak_bytes"], trial["core_peak_bytes"])
            self.assertEqual(impl["summary"][case]["working_peak_bytes"], trial["working_peak_bytes"])
            owned = impl is report or not ({"--planar-into", "--borrowed"} & set(options))
            self.assertEqual(trial["excluded_output_bytes"], trial["output_bytes"] if owned else 0)
            if not owned:
                self.assertEqual(trial["working_peak_bytes"], trial["core_peak_bytes"])
            self.assertEqual(impl["summary"][case]["core_total_ms"], trial["core_ns"] / 1e6)
            samples.append(sample)
        ref, rust = samples
        self.assertEqual(rust["runs"][0]["caller_ns"], 0)
        self.assertEqual(ref["runs"][0]["output_bytes"], rust["runs"][0]["output_bytes"])
        if case.endswith("-encode"):
            self.assertGreater(ref["runs"][0]["caller_ns"], 0)
            check = report["comparison"][case]
            self.assertTrue(check["files_identical"] and check["quality_pass"] and check["size_pass"])
            scores = rust["reconstruction"]
            self.assertEqual(scores, ref["reconstruction"])
            self.assertEqual(scores["file_bytes"], rust["runs"][0]["output_bytes"])
            color = scores["rgb" if "--rgba" in options else "color"]
            self.assertEqual(scores["squared_error"], color["squared_error"] + scores["alpha"]["squared_error"])
            if "--lossless" in options:
                self.assertTrue(check["lossless_pass"] and color["exact"] and scores["alpha"]["exact"])
        return report, rust

    def test_synthetic_rgba_and_planar_pairs(self):
        for codec, fmt, depth in (("avif", "yuv420p10le", 10), ("heic", "yuv444p12le", 12)):
            for mode, options in (("RGBA8", ["--rgba"]),
                                  ("alpha-planar", ["--alpha-plane", fmt]),
                                  ("alpha-planar-into", ["--alpha-plane", fmt, "--planar-into"]),
                                  ("alpha-borrowed", ["--alpha-plane", fmt, "--borrowed"])):
                with self.subTest(codec=codec, mode=mode):
                    size = (65, 67)
                    options += ["--synthetic", "65x67"]
                    count = 4*65*67 if mode == "RGBA8" else fidelity.raw_size(size, fmt) + 2*65*67
                    if mode in ("RGBA8", "alpha-planar"):
                        lossless = (codec, mode) in {("heic", "RGBA8"), ("avif", "alpha-planar")}
                        encode_options = ["--lossless"] if lossless else ["--quality", "80"]
                        report, sample = self.compare(codec + "-encode", *options, *encode_options)
                        self.assertEqual(sample["input_bytes"], count)
                        self.assertEqual(report["settings"]["alpha"], "straight")
                    report, sample = self.compare(codec + "-decode", *options)
                    self.assertEqual(report["settings"]["pixels"], mode)
                    trial, = sample["runs"]
                    self.assertEqual(trial["output_bytes"], count)
                    if mode != "RGBA8":
                        self.assertEqual((sample["format"], sample["bit_depth"]), (fmt, depth))
                        self.assertIn("alpha", report["verified"])
                    if mode == "alpha-planar-into":
                        self.assertEqual(report["settings"]["buffer_mode"], "planar-into")
                        # The caller owns both the native color planes and full-resolution alpha.
                        self.assertEqual(trial["caller_buffer_bytes"], count)
                        self.assertGreater(trial["buffer_setup_ns"], 0)
                        baseline, = report["measurements"][codec + "-decode"]
                        self.assertNotIn("caller_buffer_bytes", baseline["runs"][0])
                        self.assertNotIn("buffer_setup_ns", baseline["runs"][0])
                    else:
                        self.assertNotIn("caller_buffer_bytes", trial)
                        self.assertNotIn("buffer_setup_ns", trial)
                    if mode in ("alpha-borrowed", "alpha-planar-into"):
                        # Neither mode needs the core to allocate a packed frame.
                        self.assertLess(trial["core_peak_bytes"], count)
                    else:
                        self.assertGreaterEqual(trial["core_peak_bytes"], count)
                        # Both the full-resolution alpha and the colour output are excluded.
                        self.assertLess(trial["working_peak_bytes"], 65*67)

    def test_rgba_corpus_decodes_without_reporting_fixture_settings_or_paths(self):
        with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryFile() as source:
            file = Path(folder) / "private-synthetic.avif"
            run.rgba_pattern(source, (65, 67), "gradient")
            with patch.object(sys, "argv", ["run.py", "--compare-rust", "--case", "avif-encode",
                                           "--synthetic", "65x67", "--rgba"]), file.open("wb") as out:
                run.once(run.arguments(), "avif-encode", source, (65, 67), out)
            report, _ = self.compare("avif-decode", "--corpus", folder, "--rgba")
            self.assertEqual(report["settings"]["alpha"], "stored")
            for field in ("quality", "lossless", "encode_chroma", "x265_alpha_encoder_threads"):
                self.assertNotIn(field, report["settings"])
            self.assertNotIn(folder, json.dumps(report))
            self.assertNotIn(file.name, json.dumps(report))
