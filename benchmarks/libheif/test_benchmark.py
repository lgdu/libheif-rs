# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synthetic fixtures only, including tests of the local-directory modes."""

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import run


class Statistics(unittest.TestCase):
    def test_noise_percentiles_use_raw_trials_and_nearest_rank(self):
        import p6

        def report(factor):
            runs = [{"core_ns": i * factor * 1_000_000} for i in range(101, 0, -1)]
            return {"measurements": {"avif-decode": [{"runs": runs}]}}

        result = report(2)
        result["rust"] = report(1)
        reference, rust = p6.quantiles(result)
        self.assertEqual((reference["p95_ms"], rust["p95_ms"]), (192, 96))
        self.assertEqual((rust["p50_ms"], rust["p99_ms"], rust["p100_ms"]), (51, 100, 101))

    def test_hevc_capture_converts_each_length_prefix_and_rejects_truncation(self):
        from io import BytesIO
        packet = BytesIO(bytes.fromhex("00000002 4001 00000003 4201af"))
        run.fidelity.annex_b(packet)
        self.assertEqual(packet.read(), bytes.fromhex("00000001 4001 00000001 4201af"))
        for prefix in ["00", "00000001 40", "00000004 4201af", "00000002 4001 00"]:
            with self.assertRaisesRegex(RuntimeError, "NAL length"):
                run.fidelity.annex_b(BytesIO(bytes.fromhex(prefix)))

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "NumPy required for encode comparison")
    def test_rgb_quality_handles_exact_and_partial_blocks(self):
        from io import BytesIO
        black = bytes(9*3*3)
        white = bytes([255])*len(black)
        for other in [black, white]:
            score = run.fidelity.metrics(BytesIO(black), BytesIO(other), (9, 3))
            if other == black:
                self.assertIsNone(score["psnr_db"])
                self.assertEqual(score["squared_error"], 0)
                self.assertEqual(score["ssim"], 1)
            else:
                self.assertEqual(score["psnr_db"], 0)
                self.assertAlmostEqual(score["ssim"], 0.0001 / 1.0001)

    def test_rust_acceptance_uses_unrounded_independent_budgets(self):
        ref = {"core_total_ms": 2, "core_peak_bytes": 1001, "target_core_ms": 1,
               "working_peak_bytes": 101, "target_working_peak_bytes": 70}
        for ms, peak, time_ok, heap_ok in [(1, 70, True, True), (1.000001, 70, False, True),
                                          (0.5, 71, True, False)]:
            stats = run.compare_core(ref, {"core_total_ms": ms, "core_peak_bytes": 1001,
                                           "working_peak_bytes": peak})
            self.assertAlmostEqual(stats["peak_reduction_fraction"], 1 - peak / 101)
            self.assertEqual(stats["time_pass"], time_ok)
            self.assertEqual(stats["heap_pass"], heap_ok)
            self.assertEqual(stats["passed"], time_ok and heap_ok)

    def test_zero_working_budget_has_no_relative_reduction(self):
        ref = dict(core_total_ms=2, target_core_ms=1, core_peak_bytes=1024,
                   working_peak_bytes=0, target_working_peak_bytes=0)
        for peak in (0, 1):
            rust = dict(core_total_ms=1, core_peak_bytes=1024, working_peak_bytes=peak)
            result = run.compare_core(ref, rust)
            self.assertIsNone(result["peak_reduction_fraction"])
            self.assertEqual(result["heap_pass"], peak == 0)
            self.assertEqual(result["passed"], peak == 0)

    def test_differences_keep_negative_values(self):
        rgb = dict(total_ms=10, peak_rss_mib=20)
        delta = run.differences(rgb, dict(total_ms=9), dict(total_ms=11, peak_rss_mib=21))
        self.assertEqual(delta["rgb_minus_direct_ms"], -1)
        self.assertEqual(delta["i420_minus_direct_ms"], -2)
        self.assertFalse(any("budget" in key for key in delta))

    def test_core_budgets_use_per_image_medians_and_peak_live_bytes(self):
        def sample(n, times, output, peaks):
            return {"sample": n, "runs": [
                {"core_ns": ms * 1_000_000, "core_peak_bytes": total, "working_peak_bytes": working,
                 "output_bytes": output, "excluded_output_bytes": output}
                for ms, (total, working) in zip(times, peaks, strict=True)
            ]}

        # The largest total peak and working peak occur in different samples.
        # Neither maximum is tied to the median trial or the final output size.
        s = run.summarize([
            sample(1, [3, 1, 99], 1000, [(1017, 20), (1019, 19), (1020, 30)]),
            sample(2, [6, 4, 5], 100, [(140, 101), (150, 50), (160, 65)]),
        ])
        self.assertEqual((s["core_total_ms"], s["target_core_ms"]), (8, 4))
        self.assertEqual((s["core_peak_bytes"], s["core_peak_mib"]), (1020, 1020 / 2**20))
        self.assertEqual((s["working_peak_bytes"], s["working_peak_mib"]), (101, 101 / 2**20))
        self.assertEqual(s["target_working_peak_bytes"], 70)
        self.assertNotIn("target_core_peak_bytes", s)
        self.assertNotIn("peak_rss_mib", s)
        self.assertEqual(s["slowest_sample"], 2)

    def test_output_equality_requires_identical_bytes(self):
        with tempfile.TemporaryFile() as a, tempfile.TemporaryFile() as b:
            a.write(b"same length")
            b.write(b"xxxx length")
            with self.assertRaisesRegex(RuntimeError, "refusing to compare"):
                run.require_same(a, b, "test")

    def test_borrowed_heap_requires_real_counters_including_intermediate_allocations(self):
        args = SimpleNamespace(borrowed=True, threads=1, warnings=set())
        with tempfile.TemporaryFile() as source, patch.object(run.subprocess, "run") as worker:
            def read(counters):
                worker.return_value = SimpleNamespace(
                    returncode=0, stdout=f"9 7 126 1000 0 0 {counters}".encode(), stderr=b"")
                return run.rust_once(args, "avif-decode", source, (9, 7), "heap")

            self.assertEqual(read("0 0 0 0")["working_peak_bytes"], 0)
            self.assertEqual(worker.call_args.args[0][1], "heap-borrowed")
            heap = read("28 1 28 0")
            self.assertEqual((heap["core_peak_bytes"], heap["working_peak_bytes"]), (28, 28))
            self.assertEqual(heap["excluded_output_bytes"], 0)
            for counters in ("", "0", "28 1", "0 1 0 0", "1 0 1 0", "-1 -1 -1 0", "28 1 27 0", "126 1 0 126"):
                with self.subTest(counters=counters), self.assertRaises(RuntimeError):
                    read(counters)
            args.borrowed, args.planar = False, True
            with self.assertRaisesRegex(RuntimeError, "heap tracking"):
                read("0 0 0 0")

    def test_native_verification_checks_ten_bit_lsb_and_complete_chroma(self):
        # A 3x3 4:2:0 picture has nine Y values and four each for U and V.
        args = SimpleNamespace(pattern="gradient")
        header = bytes([0, 1, 0, 13, 0, 6, 1, 10, 0])
        frame = header + bytes((9 + 4 + 4)*2)

        def write_reference(args, case, stream, size, dest, mode):
            self.assertEqual(mode, "verify-native")
            dest.write(frame)

        def write_rust(args, case, stream, size, mode, dest):
            self.assertEqual(mode, "verify-native")
            dest.write(frame[:-2] + b"\x01\x00")

        with patch.object(run, "once", write_reference), patch.object(run, "rust_once", write_rust):
            with self.assertRaisesRegex(RuntimeError, "mismatch"):
                run.verify_planes(args, "avif-decode", None, (3, 3))
            frame = frame[:-2]
            with self.assertRaisesRegex(RuntimeError, "plane size"):
                run.verify_planes(args, "avif-decode", None, (3, 3))

    def test_warmup_is_discarded(self):
        args = SimpleNamespace(warmup=2, runs=3)
        with patch.object(run, "once", side_effect=[(None, n) for n in range(5)]):
            self.assertEqual(run.measure(args, "avif-encode", None, None), [2, 3, 4])

    def test_sum_of_image_medians_and_global_peak(self):
        def sample(number, times, peaks):
            return {"sample": number, "runs": [
                {"elapsed_ns": t * 1_000_000, "peak_rss_kib": p * 1024}
                for t, p in zip(times, peaks)
            ]}

        table = run.summarize([
            sample(1, [3, 1, 99], [8, 10, 20]),
            sample(2, [6, 4, 5], [2, 3, 4]),
        ])
        self.assertEqual(table, {
            "samples": 2, "total_ms": 8, "p50_ms": 4, "p95_ms": 5,
            "slowest_sample": 2, "peak_rss_mib": 20,
        })


class Reference(unittest.TestCase):
    size = (129, 97)

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.output = self.root / "report.json"

    def cli(self, *options, success=True):
        result = subprocess.run(
            [sys.executable, run.__file__, "--output", self.output, *options],
            capture_output=True, text=True, timeout=90,
        )
        messages = result.stdout + result.stderr
        self.assertNotIn(str(self.root), messages)
        self.assertNotIn("private", messages)
        if not success:
            self.assertNotEqual(result.returncode, 0, messages)
            return messages
        self.assertEqual(result.returncode, 0, messages)
        data = self.output.read_text(encoding="utf-8")
        self.assertNotIn("private", data)
        self.assertNotIn(str(self.root), data)
        return json.loads(data)

    def fixture(self, fmt):
        path = self.root / ("private." + fmt.upper())
        with tempfile.TemporaryFile() as raw, path.open("wb") as compressed:
            run.pattern(raw, self.size)
            args = SimpleNamespace(quality=64, threads=1, warnings=set())
            run.once(args, fmt + "-encode", raw, self.size, compressed)
        return path

    def test_four_cases(self):
        data = self.cli("--synthetic", "129x97", "--warmup", "1", "--runs", "2")
        self.assertEqual(data["scope"], "libheif-core")
        self.assertEqual(data["schema"], 3)
        self.assertEqual(data["settings"]["heap_metric"], "working_peak_bytes")
        self.assertEqual(data["versions"]["libheif"], "1.23.7")
        for codec in ("x265", "libde265", "aom", "dav1d", "dav1d_runtime"):
            self.assertTrue(data["versions"][codec])
        self.assertEqual(set(data["summary"]), set(run.CASES))
        for case in run.CASES:
            sample, = data["measurements"][case]
            self.assertEqual((sample["width"], sample["height"]), self.size)
            self.assertEqual(len(sample["runs"]), 2)
            for trial in sample["runs"]:
                for field in ("core_ns", "core_peak_bytes", "allocations", "output_bytes",
                              "native_ns", "native_calls"):
                    self.assertGreater(trial[field], 0)
                self.assertEqual(trial["core_ns"] + trial["native_ns"] + trial["caller_ns"],
                                 trial["operation_ns"])
                self.assertNotIn("peak_rss_kib", trial)
                self.assertGreaterEqual(trial["core_peak_bytes"], 129 * 97 * 3)
                self.assertEqual(trial["excluded_output_bytes"], trial["output_bytes"])
                self.assertLessEqual(trial["working_peak_bytes"], trial["core_peak_bytes"])
                self.assertGreaterEqual(trial["working_peak_bytes"], trial["core_peak_bytes"] - trial["output_bytes"])
                if case.endswith("-decode"):
                    self.assertEqual(trial["output_bytes"], 129 * 97 * 3)
                    self.assertEqual(trial["caller_ns"], 0)
                else:
                    self.assertGreater(trial["caller_ns"], 0)
            self.assertEqual(data["summary"][case], run.summarize([sample]))

    def test_whole_process_only_for_diagnostics(self):
        data = self.cli("--synthetic", "129x97", "--end-to-end", "--case", "heic-decode",
                        "--warmup", "0", "--runs", "1")
        self.assertEqual(data["scope"], "end-to-end")
        self.assertEqual(data["schema"], 2)
        self.assertNotIn("heap_metric", data["settings"])
        stats = data["summary"]["heic-decode"]
        self.assertGreater(stats["peak_rss_mib"], 0)
        self.assertFalse(any("target" in key for key in stats))

    @unittest.skipUnless(run.RUST_WORKERS["avif-decode"].is_file(), "build the optional Rust comparison worker")
    def test_paired_avif_decode(self):
        data = self.cli("--compare-rust", "--synthetic", "129x97", "--pattern", "noise",
                        "--threads", "2", "--warmup", "1", "--runs", "2")
        self.assertEqual(data["scope"], "avif-core-comparison")
        self.assertEqual(data["schema"], 3)
        case = "avif-decode"
        self.assertEqual(list(data["summary"]), [case])
        self.assertEqual(data["verified"], ["RGB8", "I420", "NCLX"])
        self.assertEqual(data["versions"]["dav1d_runtime"], data["versions"]["rust_dav1d"])
        rust = data["rust"]["summary"][case]
        self.assertEqual(rust["core_peak_bytes"], 129 * 97 * 3)
        self.assertEqual(rust["working_peak_bytes"], 0)
        self.assertNotIn("target_working_peak_bytes", rust)
        self.assertEqual(data["comparison"][case], run.compare_core(data["summary"][case], rust))
        for impl in [data, data["rust"]]:
            sample, = impl["measurements"][case]
            self.assertEqual((sample["format"], sample["bit_depth"]), ("yuv420p", 8))
            self.assertEqual(len(sample["runs"]), 2)
            for r in sample["runs"]:
                self.assertEqual(r["core_ns"] + r["native_ns"], r["operation_ns"])
                self.assertEqual(r["output_bytes"], 129 * 97 * 3)
                self.assertEqual(r["excluded_output_bytes"], r["output_bytes"])
                self.assertGreater(r["native_calls"], 0)
                self.assertNotIn("peak_rss_kib", r)

    @unittest.skipUnless(run.RUST_DECODERS["avif-decode"].is_file(), "build the AVIF decoder worker")
    def test_p6_generated_color_ranges_and_odd_edges(self):
        import p6

        expected = []
        for fmt in ("yuv420p10le", "yuv444p", "yuv444p10le"):
            for kind, nclx in (("gradient", [1, 13, 6, 1]), ("limited", [1, 1, 1, 0])):
                sample = self.root / f"private-{fmt}-{kind}.avif"
                p6.avif(sample, fmt, 129, 97, kind)
                expected.append((fmt, nclx))
        case = "avif-decode"
        data = self.cli("--compare-rust", "--case", case, "--corpus", self.root,
                        "--warmup", "0", "--runs", "1")
        samples = data["rust"]["measurements"][case]
        self.assertEqual([(s["format"], s["nclx"]) for s in samples], expected)

    @unittest.skipUnless(run.RUST_DECODERS["avif-decode"].is_file(), "build the AVIF decoder worker")
    def test_paired_avif_native_depth_and_chroma_from_corpus(self):
        case = "avif-decode"
        formats = [("yuv420p10le", 10), ("yuv444p", 8), ("yuv444p10le", 10)]
        for fmt, depth in formats:
            sample = self.root / f"private-{fmt}.avif"
            subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                            f"testsrc2=size=128x96:rate=1,format={fmt}", "-frames:v", "1",
                            "-pix_fmt", fmt, "-c:v", "libaom-av1", "-cpu-used", "6", "-threads", "1",
                            "-still-picture", "1", sample], check=True)
            # Verify that the reference plane packet holds the actual source
            # samples, rather than a downsampled or truncated reconstruction.
            expected = subprocess.check_output(["ffmpeg", "-v", "error", "-c:v", "libaom-av1",
                                                "-threads", "1", "-i", sample, "-frames:v", "1",
                                                "-pix_fmt", fmt, "-f", "rawvideo", "pipe:1"])
            with sample.open("rb") as source, tempfile.TemporaryFile() as planes:
                args = SimpleNamespace(warnings=set(), quality=80, threads=1)
                run.once(args, case, source, (128, 96), planes, "verify-native")
                planes.seek(7)
                self.assertEqual(planes.read(2), bytes([depth, int(fmt.startswith("yuv444p"))]))
                self.assertEqual(planes.read(), expected)
        data = self.cli("--compare-rust", "--case", case, "--corpus", self.root,
                        "--warmup", "0", "--runs", "1")
        self.assertEqual(data["verified"], ["RGB8", "I010", "I410", "I444", "NCLX"])
        self.assertNotIn("encode_chroma", data["settings"])
        self.assertEqual(data["settings"]["codec_threads"], 1)
        for impl in (data, data["rust"]):
            samples = impl["measurements"][case]
            self.assertEqual([(s["format"], s["bit_depth"]) for s in samples], formats)
            for sample in samples:
                self.assertEqual(len(sample["nclx"]), 4)
                trial, = sample["runs"]
                self.assertGreater(trial["native_ns"], 0)
                self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                self.assertEqual(trial["output_bytes"], 128*96*3)
                self.assertGreaterEqual(trial["core_peak_bytes"], 128*96*3)

    @unittest.skipUnless(run.RUST_WORKERS["avif-decode"].is_file(), "build the optional Rust comparison worker")
    def test_limited_range_verification_preserves_source_profile(self):
        # FFmpeg 7.1.5, synthetic red, 34x4, libaom still-picture, CRF 28,
        # TV range and BT.709 matrix. Exercises both a vector and a tail.
        picture = bytes.fromhex(
            "00000020667479706176696600000000617669666d6966316d6961664d413142"
            "000000f96d657461000000000000002f68646c72000000000000000070696374"
            "0000000000000000000000005069637475726548616e646c6572000000000e70"
            "69746d0000000000010000001e696c6f63000000004400000100010000000100"
            "0001210000001f0000002869696e660000000000010000001a696e6665020000"
            "000001000061763031436f6c6f72000000006a697072700000004b6970636f00"
            "0000146973706500000000000000220000000400000010706978690000000003"
            "0808080000000c6176314381000c0000000013636f6c726e636c780002000200"
            "01000000001769706d61000000000000000100010401028304000000276d6461"
            "740a09181461db20404020803212170000004800000004571998e4a946a6f9a8")
        (self.root / "private.avif").write_bytes(picture)
        data = self.cli("--compare-rust", "--corpus", self.root, "--warmup", "0", "--runs", "1")
        self.assertEqual(data["verified"], ["RGB8", "I420", "NCLX"])
        self.assertEqual(data["rust"]["summary"]["avif-decode"]["core_peak_bytes"], 34 * 4 * 3)

    @unittest.skipUnless(run.RUST_WORKERS["avif-decode"].is_file(), "build the optional Rust comparison worker")
    def test_rust_corpus_uses_only_avif_and_rejects_unsupported_items(self):
        path = self.fixture("avif")
        self.fixture("heic")
        opts = ["--corpus", self.root, "--compare-rust", "--warmup", "0", "--runs", "1"]
        data = self.cli(*opts)
        sample, = data["rust"]["measurements"]["avif-decode"]
        self.assertEqual(sample["input_bytes"], path.stat().st_size)
        self.output.unlink()
        # A primary item without a compatible brand must not get a pass.
        path.write_bytes(path.read_bytes().replace(b"avif", b"mif1", 2))
        self.cli(*opts, success=False)
        self.assertFalse(self.output.exists())

    def test_plane_modes_require_explicit_paired_decoders(self):
        for options in ([], ["--case", "heic-decode"], ["--compare-rust"],
                        ["--compare-codecs", "--case", "avif-decode"],
                        ["--end-to-end", "--case", "avif-decode"],
                        ["--compare-rust", "--case", "heic-encode"],
                        ["--compare-rust", "--case", "avif-decode", "--case", "avif-encode"]):
            for flag in ("--planar", "--borrowed"):
                with self.subTest(options=options, flag=flag):
                    error = self.cli("--synthetic", "128x96", flag, *options, success=False)
                    self.assertIn(flag + " requires", error)
                    self.assertFalse(self.output.exists())
        error = self.cli("--synthetic", "128x96", "--compare-rust", "--case", "avif-decode",
                         "--planar", "--borrowed", success=False)
        self.assertIn("not allowed with argument", error)

    @unittest.skipUnless(all(p.is_file() for p in run.RUST_DECODERS.values()), "build both Rust workers")
    def test_planar_measures_visible_ten_bit_planes_and_checks_rgb(self):
        import p6

        w, h = self.size
        p6.heic10(self.root / "private.heic", w, h, "gradient")
        p6.avif(self.root / "private.avif", "yuv444p10le", w, h, "limited")
        data = self.cli("--compare-rust", "--planar", "--case", "heic-decode", "--case", "avif-decode",
                        "--corpus", self.root, "--warmup", "0", "--runs", "1")
        self.assertEqual(data["scope"], "decode-planar-core-comparison")
        self.assertEqual(data["settings"]["pixels"], "planar")
        self.assertEqual(data["verified"], ["RGB8", "I010", "I410", "NCLX"])
        for case, fmt, nclx, size in (
            ("heic-decode", "yuv420p10le", [1, 13, 6, 1], 2*(w*h + 2*((w+1)//2)*((h+1)//2))),
            ("avif-decode", "yuv444p10le", [1, 1, 1, 0], 6*w*h),
        ):
            for impl in (data, data["rust"]):
                sample, = impl["measurements"][case]
                self.assertEqual((sample["format"], sample["bit_depth"], sample["nclx"]), (fmt, 10, nclx))
                trial, = sample["runs"]
                self.assertEqual(trial["output_bytes"], size)
                self.assertEqual(trial["caller_ns"], 0)
                self.assertGreater(trial["native_ns"], 0)
                self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                self.assertGreaterEqual(trial["core_peak_bytes"], size)
            self.assertEqual(data["comparison"][case],
                             run.compare_core(data["summary"][case], data["rust"]["summary"][case]))

    @unittest.skipUnless(run.RUST_WORKERS["heic-decode"].is_file(), "build the Rust HEIC worker")
    def test_borrowed_heic_uses_native_rows_with_no_owned_output(self):
        import p6

        case = "heic-decode"
        w, h = self.size
        p6.heic10(self.root / "private.heic", w, h, "gradient")
        data = self.cli("--compare-rust", "--case", case, "--borrowed", "--corpus", self.root,
                        "--warmup", "0", "--runs", "1")
        self.assertEqual(data["scope"], "heic-borrowed-core-comparison")
        self.assertEqual(data["settings"]["pixels"], "borrowed")
        self.assertEqual(data["verified"], ["RGB8", "I010", "NCLX"])
        length = 2*(w*h + 2*((w+1)//2)*((h+1)//2))
        for impl in (data, data["rust"]):
            sample, = impl["measurements"][case]
            self.assertEqual(sample["nclx"], [1, 13, 6, 1])
            trial, = sample["runs"]
            self.assertEqual(trial["output_bytes"], length)
            self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
            self.assertGreater(trial["native_ns"], 0)
        self.assertLess(data["rust"]["summary"][case]["core_peak_bytes"], length)

    @unittest.skipUnless(run.RUST_WORKERS["heic-decode"].is_file(), "build the Rust HEIC worker")
    def test_paired_heic_main10_native_samples_and_clean_aperture(self):
        import p6

        case = "heic-decode"
        fixtures = [(129, 97, "gradient", [1, 13, 6, 1]), (128, 96, "limited", [1, 1, 1, 0])]
        args = SimpleNamespace(warnings=set(), quality=80, threads=1)
        for w, h, kind, _ in fixtures:
            sample = self.root / f"private-{kind}.heic"
            p6.heic10(sample, w, h, kind)
            if w % 2:
                self.assertIn(b"clap", sample.read_bytes())
            # FFmpeg decodes the HEVC payload independently of libde265.
            # Apply the fixture's top-left clean aperture before comparing.
            with sample.open("rb") as source, tempfile.TemporaryFile() as planes, \
                    tempfile.TemporaryFile() as independent:
                run.once(args, case, source, (w, h), planes, "verify-native")
                run.fidelity.independent_decode(run.once, args, "heic-encode", source, (w, h), independent)
                self.assertEqual(independent.tell(), 2 * (w*h + 2*((w+1)//2)*((h+1)//2)))
                planes.seek(7)
                self.assertEqual(planes.read(2), bytes([10, 0]))
                independent.seek(0)
                self.assertEqual(planes.read(), independent.read())
        data = self.cli("--compare-rust", "--case", case, "--corpus", self.root,
                        "--warmup", "0", "--runs", "1")
        self.assertEqual(data["verified"], ["RGB8", "I010", "NCLX"])
        for impl in (data, data["rust"]):
            samples = impl["measurements"][case]
            self.assertEqual(len(samples), len(fixtures))
            for sample, (w, h, _, nclx) in zip(samples, fixtures):
                self.assertEqual((sample["width"], sample["height"]), (w, h))
                self.assertEqual((sample["format"], sample["bit_depth"]), ("yuv420p10le", 10))
                self.assertEqual(sample["nclx"], nclx)
                trial, = sample["runs"]
                self.assertGreater(trial["native_ns"], 0)
                self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                self.assertEqual(trial["output_bytes"], w*h*3)
                self.assertGreaterEqual(trial["core_peak_bytes"], w*h*3)

    @unittest.skipUnless(run.RUST_WORKERS["heic-decode"].is_file(), "build the Rust HEIC worker")
    def test_rust_heic_odd_crop_and_filtered_corpus(self):
        path = self.fixture("heic")
        (self.root / "private.avif").write_bytes(b"not read in the selected lane")
        data = self.cli("--compare-rust", "--case", "heic-decode", "--corpus", self.root,
                        "--warmup", "1", "--runs", "2")
        case = "heic-decode"
        self.assertEqual(data["scope"], "heic-core-comparison")
        self.assertEqual(data["versions"]["libde265_runtime"], data["versions"]["rust_libde265"])
        self.assertEqual(data["verified"], ["RGB8", "I420", "NCLX"])
        sample, = data["rust"]["measurements"][case]
        self.assertEqual((sample["width"], sample["height"]), self.size)
        self.assertEqual(sample["input_bytes"], path.stat().st_size)
        self.assertEqual(len(sample["runs"]), 2)
        for r in sample["runs"]:
            self.assertEqual(r["core_ns"] + r["native_ns"], r["operation_ns"])
            self.assertEqual(r["core_peak_bytes"], 129 * 97 * 3)
            self.assertEqual(r["allocations"], 1)
            self.assertGreater(r["native_calls"], 0)
            self.assertNotIn("peak_rss_kib", r)

    @unittest.skipUnless(all(p.is_file() for p in run.RUST_DECODERS.values()), "build both Rust workers")
    def test_independent_rust_lanes_with_limited_range(self):
        data = self.cli("--compare-rust", "--synthetic", "160x96", "--pattern", "limited",
                        "--case", "heic-decode", "--case", "avif-decode", "--warmup", "0", "--runs", "1")
        self.assertEqual(data["scope"], "decode-core-comparison")
        self.assertEqual(data["settings"]["input"], "synthetic-limited-bt709-v1")
        self.assertEqual(set(data["comparison"]), set(run.RUST_DECODERS))
        for case in run.RUST_DECODERS:
            ref = data["summary"][case]
            rust = data["rust"]["summary"][case]
            self.assertEqual(data["comparison"][case], run.compare_core(ref, rust))
            self.assertNotIn("target_core_ms", rust)
            self.assertEqual(rust["core_peak_bytes"], 160 * 96 * 3)

    def assert_paired_encoding(self, case, size, pattern, backend, decoder):
        w, h = size
        data = self.cli("--compare-rust", "--case", case, "--synthetic", f"{w}x{h}",
                        "--pattern", pattern, "--warmup", "0", "--runs", "2", "--quality", "65")
        self.assertEqual(data["scope"], case + "-core-comparison")
        self.assertEqual(data["versions"][backend + "_runtime"], data["versions"]["rust_" + backend])
        self.assertEqual(data["settings"]["nclx"], [1, 13, 6, 1])
        self.assertEqual(data["verified"], ["RGB8", "I420", "NCLX", case[:4].upper(), "FFmpeg/" + decoder])
        ref, = data["measurements"][case]
        rust, = data["rust"]["measurements"][case]
        scores = rust["reconstruction"]
        self.assertEqual(ref["reconstruction"], scores)
        self.assertGreater(scores["psnr_db"], 0)
        self.assertLess(scores["ssim"], 1)
        self.assertEqual(len(rust["runs"]), 2)
        minimum = 64 if case == "heic-encode" else 0
        padded_i420 = max(minimum, (w+1) & ~1) * max(minimum, (h+1) & ~1) * 3//2
        for r in rust["runs"]:
            self.assertEqual(r["core_ns"] + r["native_ns"], r["operation_ns"])
            self.assertGreater(r["native_calls"], 0)
            self.assertEqual(r["caller_ns"], 0)
            self.assertEqual(r["output_bytes"], scores["file_bytes"])
            self.assertEqual(r["allocations"], 2)
            self.assertEqual(r["core_peak_bytes"], padded_i420 + scores["file_bytes"])
            self.assertEqual(r["working_peak_bytes"], padded_i420)
            self.assertEqual(r["excluded_output_bytes"], scores["file_bytes"])
        check = data["comparison"][case]
        self.assertTrue(check["files_identical"] and check["quality_pass"] and check["size_pass"])
        self.assertEqual(check["passed"], check["time_pass"] and check["heap_pass"])
        return data

    @unittest.skipUnless(run.RUST_ENCODERS["avif-encode"].is_file(), "build the AVIF encoder worker")
    def test_avif_encode_full_file_fidelity_and_counters(self):
        # Exceed FFmpeg's pipe read-ahead buffer so this also exercises
        # seeking back to the first AVIF item during independent decode.
        self.assert_paired_encoding("avif-encode", (385, 257), "noise", "aom", "libaom-av1")

    @unittest.skipUnless(run.RUST_ENCODERS["heic-encode"].is_file(), "build the HEIC encoder worker")
    def test_heic_encode_full_file_cropped_fidelity_and_counters(self):
        data = self.assert_paired_encoding("heic-encode", self.size, "gradient", "x265", "hevc")
        self.assertEqual(data["settings"]["x265_preset"], "medium")
        self.assertEqual(data["settings"]["x265_pools"], "none")

    def assert_paired_encoding_from_corpus(self, case):
        self.fixture("heic")
        self.fixture("avif")
        data = self.cli("--corpus", self.root, "--compare-rust", "--case", case,
                        "--warmup", "0", "--runs", "1")
        samples = data["rust"]["measurements"][case]
        self.assertEqual([s["input_bytes"] for s in samples], [129*97*3]*2)
        self.assertTrue(data["comparison"][case]["files_identical"])

    @unittest.skipUnless(run.RUST_ENCODERS["avif-encode"].is_file(), "build the AVIF encoder worker")
    def test_avif_encode_from_corpus_uses_same_decoded_rgb(self):
        self.assert_paired_encoding_from_corpus("avif-encode")

    @unittest.skipUnless(run.RUST_ENCODERS["heic-encode"].is_file(), "build the HEIC encoder worker")
    def test_heic_encode_from_corpus_uses_same_decoded_rgb(self):
        self.assert_paired_encoding_from_corpus("heic-encode")

    @unittest.skipUnless(run.RUST_ENCODERS["heic-encode"].is_file(), "build the HEIC encoder worker")
    def test_heic_quality_mapping_matches_reference_files(self):
        # Odd quality values exercise the half steps in the x265 CRF mapping.
        for size in [(64, 64), self.size]:
            for quality in (0, 1, 50, 79, 80, 81, 99, 100):
                with self.subTest(size=size, quality=quality), tempfile.TemporaryFile() as rgb, \
                        tempfile.TemporaryFile() as reference, tempfile.TemporaryFile() as rust:
                    args = SimpleNamespace(threads=1, quality=quality, warnings=set())
                    run.pattern(rgb, size)
                    run.once(args, "heic-encode", rgb, size, reference)
                    run.rust_once(args, "heic-encode", rgb, size, "time", rust)
                    run.require_same(reference, rust, "HEIC quality mapping")

    @unittest.skipUnless(run.RUST_ENCODERS["heic-encode"].is_file(), "build the HEIC encoder worker")
    def test_heic_small_picture_diagnostic(self):
        result = subprocess.check_output(
            [sys.executable, Path(run.__file__).with_name("check_small_heic.py")], timeout=90,
        )
        data = json.loads(result)
        self.assertEqual(data["scope"], "heic-small-ctu-diagnostic")
        pictures = data["samples"]
        self.assertEqual([(p["width"], p["height"]) for p in pictures],
                         [(1, 1), (32, 32), (49, 98), (63, 64)])
        for picture in pictures:
            self.assertTrue(picture["files_identical"])
            self.assertEqual(picture["reference"], picture["rust"])
            self.assertGreater(picture["rust"]["file_bytes"], 0)
            self.assertLessEqual(picture["rust"]["ssim"], 1.0)

    @unittest.skipUnless(run.RUST_ENCODERS["heic-encode"].is_file(), "build the HEIC encoder worker")
    def test_heic_paired_small_pictures(self):
        for size in [(31, 32), (63, 64)]:
            with self.subTest(size=size):
                self.assert_paired_encoding("heic-encode", size, "noise", "x265", "hevc")
                self.output.unlink()

    def test_rust_encode_rejects_unmatched_settings(self):
        for case in run.RUST_ENCODERS:
            for option in [("--case", "heic-decode"), ("--pattern", "limited")]:
                self.cli("--synthetic", "64x64", "--compare-rust", "--case", case,
                         *option, success=False)
                self.assertFalse(self.output.exists())
        msg = self.cli("--synthetic", "64x64", "--compare-rust", "--case", "heic-encode",
                       "--case", "avif-encode", success=False)
        self.assertIn("run each encode comparison separately", msg)

    def test_codec_comparison(self):
        data = self.cli("--synthetic", "160x96", "--pattern", "noise", "--compare-codecs",
                        "--warmup", "1", "--runs", "2")
        self.assertEqual(data["schema"], 2)
        diag = data["diagnostics"]
        self.assertEqual(data["scope"], "codec-diagnostic")
        self.assertNotIn("target_", json.dumps(data))
        self.assertEqual(data["settings"]["input"], "synthetic-noise-v1")
        for case in run.CASES:
            encoding = case.endswith("-encode")
            self.assertEqual(diag["verified"][case], "bitstream" if encoding else "I420")
            base, = data["measurements"][case]
            planar, = diag["i420"]["measurements"][case]
            direct, = diag["direct"]["measurements"][case]
            for sample in (base, planar, direct):
                self.assertEqual(len(sample["runs"]), 2)
            for trial in base["runs"] + planar["runs"]:
                self.assertGreater(trial["plugin_ns"], 0)
                self.assertEqual(trial["plugin_ns"] + trial["outside_plugin_ns"], trial["elapsed_ns"])
                self.assertLessEqual(trial["pre_plugin_peak_kib"], trial["through_plugin_peak_kib"])
                self.assertLessEqual(trial["through_plugin_peak_kib"], trial["peak_rss_kib"])
            if encoding:
                self.assertEqual(planar["input_bytes"], 160 * 96 * 3 // 2)
                self.assertEqual(planar["input_bytes"], direct["input_bytes"])
            else:
                self.assertEqual(base["input_bytes"], planar["input_bytes"])
                self.assertEqual(direct["runs"][0]["output_bytes"], 160 * 96 * 3 // 2)
            self.assertEqual(diag["differences"][case], run.differences(
                data["summary"][case], diag["i420"]["summary"][case], diag["direct"]["summary"][case]))

    def test_unsupported_direct_layout_does_not_create_report(self):
        msg = self.cli("--synthetic", "129x97", "--compare-codecs", "--case", "heic-encode",
                       "--warmup", "0", "--runs", "1", success=False)
        self.assertIn("even dimensions", msg)
        self.assertFalse(self.output.exists())

    def test_multithreaded_dav1d_drain(self):
        data = self.cli("--synthetic", "160x96", "--compare-codecs", "--threads", "2",
                        "--case", "avif-decode", "--warmup", "0", "--runs", "1")
        self.assertEqual(data["diagnostics"]["verified"], {"avif-decode": "I420"})

    def test_original_files_for_decode_and_shared_pixels_for_encode(self):
        originals = {fmt: self.fixture(fmt) for fmt in ("heic", "avif")}
        (self.root / "ignored.heic").symlink_to(originals["heic"])
        data = self.cli("--corpus", self.root, "--warmup", "0", "--runs", "1")
        for fmt, path in originals.items():
            decoded, = data["measurements"][fmt + "-decode"]
            self.assertEqual(decoded["input_bytes"], path.stat().st_size)
            encoded = data["measurements"][fmt + "-encode"]
            self.assertEqual([s["sample"] for s in encoded], [1, 2])
            self.assertTrue(all(s["input_bytes"] == 129 * 97 * 3 for s in encoded))

    @unittest.skipUnless(importlib.util.find_spec("PIL"), "optional Pillow dependency")
    def test_rgb_input_prepares_a_decode_fixture(self):
        with (self.root / "private.ppm").open("wb") as ppm:
            ppm.write(b"P6\n129 97\n255\n")
            run.pattern(ppm, self.size)
        data = self.cli("--rgb-dir", self.root, "--case", "avif-decode",
                        "--warmup", "0", "--runs", "1")
        self.assertEqual(list(data["summary"]), ["avif-decode"])
        self.assertEqual(data["settings"]["input"], "rgb-dir")

    def test_missing_case_invalid_file_and_existing_report(self):
        path = self.root / "private.heic"
        path.write_bytes(b"invalid")
        options = ["--corpus", self.root, "--runs", "1", "--warmup", "0"]
        self.assertIn("no inputs for avif-decode", self.cli(*options, success=False))
        self.assertIn("sample 1", self.cli(*options, "--case", "heic-decode", success=False))
        self.assertFalse(self.output.exists())
        self.output.write_text("previous", encoding="utf-8")
        self.assertIn("output exists", self.cli("--synthetic", "129x97", success=False))
        self.assertEqual(self.output.read_text(encoding="utf-8"), "previous")
