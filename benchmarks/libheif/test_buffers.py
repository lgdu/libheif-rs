# SPDX-License-Identifier: LGPL-3.0-or-later
"""Caller-provided encoder and decoder buffers. All fixtures are generated."""
from contextlib import redirect_stderr
from io import StringIO
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import fidelity
import p6
import run


class BufferProtocol(unittest.TestCase):
    def test_reject_conflicting_modes_and_unsupported_cases(self):
        encode = ["--in-place", "--case", "heic-encode", "--input-format", "gray"]
        decode = ["--planar-into", "--case", "heic-decode"]
        paired = ["--compare-rust"]
        invalid = [
            encode, decode, paired + ["--planar-into"],
            paired + ["--planar-into", "--case", "heic-encode"],
            paired + ["--in-place", "--case", "heic-encode"],
            paired + ["--in-place", "--case", "avif-encode", "--input-format", "yuv420p"],
            paired + encode + ["--case", "avif-encode"],
            paired + decode + ["--case", "avif-encode"],
            paired + decode + ["--input-format", "gray"],
        ]
        for flag in ("--borrowed", "--planar", "--in-place"):
            invalid.append(paired + decode + [flag])
        for options in invalid:
            with self.subTest(options=options), patch.object(
                    sys, "argv", ["run.py", "--synthetic", "65x67", *options]):
                with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                    run.arguments()
                self.assertEqual(error.exception.code, 2)

    def test_decode_size_and_setup_are_independent_of_measured_time(self):
        args = SimpleNamespace(planar_into=True, warnings=set(), threads=1)
        with tempfile.TemporaryFile() as source, patch.object(run.subprocess, "run") as worker:
            def trial(mode, response, size=126):
                worker.return_value = SimpleNamespace(returncode=0, stdout=response.encode(), stderr=b"")
                return run.rust_once(args, "avif-decode", source, (9, 7), mode, buffer_bytes=size)

            timing = trial("time", "9 7 126 1000 300 2 0 0 0 0 126 2000")
            self.assertEqual(worker.call_args.args[0][1:], ["time-planar-into", "1", "126"])
            self.assertEqual(timing["core_ns"], 700)
            self.assertEqual(timing["caller_buffer_bytes"], 126)
            heap = trial("heap", "9 7 126 1000 0 0 0 0 0 0 126 1100")
            self.assertEqual(worker.call_args.args[0][1:], ["heap-planar-into", "1", "126"])
            self.assertEqual((heap["core_peak_bytes"], heap["allocations"]), (0, 0))
            for merged in (timing | heap, heap | timing):
                self.assertEqual(merged["buffer_setup_ns"], 2000)
            scratch = trial("heap", "9 7 126 1000 0 0 28 1 28 0 126 0")
            self.assertEqual((scratch["core_peak_bytes"], scratch["working_peak_bytes"]), (28, 28))
            self.assertEqual(scratch["excluded_output_bytes"], 0)
            for response in ("9 7 126 1000 0 0 0 0", "9 7 126 1000 0 0 0 0 126 1",
                             "9 7 126 1000 0 0 0 0 0 0 125 1", "9 7 125 1000 0 0 0 0 0 0 126 1",
                             "9 7 126 1000 0 0 0 0 0 0 126 -1", "9 7 126 1000 0 0 126 1 0 126 126 1"):
                with self.subTest(response=response), self.assertRaises(RuntimeError):
                    trial("heap", response)
            with self.assertRaisesRegex(RuntimeError, "reference plane size"):
                trial("time", "", size=None)

    def test_in_place_checks_padded_capacity_in_both_passes(self):
        args = SimpleNamespace(in_place=True, input_format="yuv422p10le", quality=80, threads=1,
                               warnings=set())
        # 5x65 pads to 64x66. 10-bit 4:2:2 uses four bytes per luma position.
        capacity = 64*66*4
        with tempfile.TemporaryFile() as source, patch.object(run.subprocess, "run") as worker:
            for mode, counters in (("time", "300 1 0 0 0 0"), ("heap", "0 0 290 1 0 290")):
                for n in (capacity, capacity-1):
                    response = f"5 65 290 900 {counters} {n} 23".encode()
                    worker.return_value = SimpleNamespace(returncode=0, stdout=response, stderr=b"")
                    if n == capacity:
                        run.rust_once(args, "heic-encode", source, (5, 65), mode)
                        self.assertEqual(worker.call_args.args[0][1:],
                                         [mode+"-in-place", "1", "5", "65", "80", "native-yuv422p10le"])
                    else:
                        with self.assertRaisesRegex(RuntimeError, "caller buffer"):
                            run.rust_once(args, "heic-encode", source, (5, 65), mode)


class PairedBuffers(unittest.TestCase):
    def compare(self, root, *options):
        output = root / "report.json"
        result = subprocess.run([sys.executable, run.__file__, "--compare-rust", "--output", output,
                                 "--warmup", "0", "--runs", "2", *options],
                                capture_output=True, text=True, timeout=90)
        messages = result.stdout + result.stderr
        self.assertNotIn(str(root), messages)
        self.assertNotIn("private", messages)
        self.assertEqual(result.returncode, 0, messages)
        data = output.read_text(encoding="utf-8")
        self.assertNotIn(str(root), data)
        self.assertNotIn("private", data)
        return json.loads(data)

    def check_counters(self, report, case, capacity):
        ref, = report["measurements"][case]
        rust, = report["rust"]["measurements"][case]
        self.assertEqual(len(rust["runs"]), 2)
        for baseline, trial in zip(ref["runs"], rust["runs"], strict=True):
            self.assertNotIn("caller_buffer_bytes", baseline)
            self.assertNotIn("buffer_setup_ns", baseline)
            self.assertEqual(trial["caller_buffer_bytes"], capacity)
            self.assertGreaterEqual(trial["buffer_setup_ns"], 0)
            self.assertEqual(trial["output_bytes"], baseline["output_bytes"])
            self.assertEqual(baseline["excluded_output_bytes"], baseline["output_bytes"])
            # In-place encoding still returns an owned file. Decode-into returns caller storage.
            excluded = trial["output_bytes"] if case.endswith("-encode") else 0
            self.assertEqual(trial["excluded_output_bytes"], excluded)
            if not excluded:
                self.assertEqual(trial["working_peak_bytes"], trial["core_peak_bytes"])
            self.assertEqual(trial["caller_ns"], 0)
            self.assertGreater(trial["native_ns"], 0)
            self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
        return rust

    @unittest.skipUnless(run.WORKER.is_file() and run.RUST_ENCODERS["heic-encode"].is_file(),
                         "build the reference and Rust HEIC encoder")
    def test_in_place_raw_and_padded_formats(self):
        case = "heic-encode"
        for fmt, w, h, capacity, lossless in (
            ("gray", 5, 3, 64*64, True),
            ("yuv420p", 65, 67, 66*68*3//2, False),
            ("yuv422p10le", 129, 97, 130*98*4, True),
            ("yuv444p10le", 128, 96, 128*96*6, False),
            ("yuv420p12le", 5, 3, 64*64*3, True),
        ):
            with self.subTest(fmt=fmt), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                source = root / "private.yuv"
                with source.open("wb") as raw:
                    fidelity.planar_pattern(raw, (w, h), "noise", fmt)
                options = ["--lossless"] if lossless else ["--quality", "80"]
                report = self.compare(root, "--case", case, "--in-place", "--input-format", fmt,
                                      "--raw-input", source, "--size", f"{w}x{h}", *options)
                self.assertEqual(report["scope"], "heic-encode-in-place-core-comparison")
                self.assertEqual(report["settings"]["buffer_mode"], "in-place")
                check = report["comparison"][case]
                self.assertTrue(check["files_identical"] and check["quality_pass"] and check["size_pass"])
                sample = self.check_counters(report, case, capacity)
                self.assertEqual(sample["input_bytes"], source.stat().st_size)
                self.assertIn("FFmpeg/hevc", report["verified"])
                if lossless:
                    self.assertTrue(check["lossless_pass"] and sample["reconstruction"]["exact"])

    @unittest.skipUnless(run.WORKER.is_file() and all(p.is_file() for p in run.RUST_DECODERS.values()),
                         "build reference and Rust decoders")
    def test_planar_into_uses_visible_rows_and_preserves_rgb_check(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            p6.heic(root / "private.heic", "yuv422p10le", 129, 97, "limited")
            p6.avif(root / "private.avif", "gray", 65, 67, "gradient")
            report = self.compare(root, "--case", "heic-decode", "--case", "avif-decode",
                                  "--planar-into", "--corpus", root)
            self.assertEqual(report["scope"], "decode-planar-into-core-comparison")
            self.assertEqual(report["settings"]["buffer_mode"], "planar-into")
            self.assertEqual(report["settings"]["pixels"], "planar-into")
            self.assertEqual(report["verified"], ["RGB8", "I210", "Y8", "NCLX"])
            for case, capacity, nclx in (("heic-decode", (129+2*65)*97*2, [1, 1, 1, 0]),
                                         ("avif-decode", 65*67, [1, 13, 6, 1])):
                sample = self.check_counters(report, case, capacity)
                self.assertEqual(sample["nclx"], nclx)
                for trial in sample["runs"]:
                    self.assertEqual(trial["output_bytes"], capacity)
                    self.assertLess(trial["core_peak_bytes"], capacity)
