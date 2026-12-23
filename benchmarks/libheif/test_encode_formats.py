# SPDX-License-Identifier: LGPL-3.0-or-later
"""P6 encode input contracts, fidelity and paired worker checks."""
from io import BytesIO
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_heic444
import fidelity
import p6
import run


class PlanarMetrics(unittest.TestCase):
    def test_heic444_differential_separates_planes(self):
        header = run.PLANE_HEADER.pack(1, 13, 6, 1, 10, 1)
        payload = bytes(12)
        changed = bytes(4) + (1023).to_bytes(2, "little") + bytes(4) + bytes([1, 0])
        compare = check_heic444.differences
        args = (header + payload, changed, (2, 1), "yuv444p10le")
        result = compare(*args)
        self.assertFalse(result["ffmpeg_identical"])
        self.assertEqual([result[p + "_max_abs"] for p in "yuv"], [0, 1023, 1])
        self.assertEqual([result[p + "_mismatch_pixels"] for p in "yuv"], [0, 1, 1])
        self.assertTrue(compare(args[0], payload, *args[2:])["ffmpeg_identical"])
        with self.assertRaises(RuntimeError):
            compare(args[0], changed[:-1], *args[2:])
        with self.assertRaises(RuntimeError):
            compare(bytes(len(header)) + payload, *args[1:])

    def test_native_peak_and_chroma_weight(self):
        # One low-bit change in the last Cr sample of a 3x1 10-bit picture.
        before = bytes(14)
        after = before[:-2] + bytes([1, 0])
        score = fidelity.metrics(BytesIO(before), BytesIO(after), (3, 1), "yuv420p10le")
        self.assertEqual(score["squared_error"], 1)
        self.assertEqual(score["max_abs_error"], 1)
        self.assertAlmostEqual(score["psnr_db"], 10*math.log10(7*1023**2))
        self.assertFalse(score["exact"])
        self.assertLess(score["ssim"], 1)
        for invalid in (after[:-1], after + bytes(1)):
            with self.assertRaises(RuntimeError):
                fidelity.metrics(BytesIO(before), BytesIO(invalid), (3, 1), "yuv420p10le")

    def test_fifth_sample_counts_and_error_domain(self):
        for fmt, count in [("gray", 15), ("yuv422p", 33), ("yuv444p", 45)]:
            for bits in (8, 10):
                name = fmt if bits == 8 else fmt + "10le"
                with self.subTest(fmt=name):
                    src = BytesIO()
                    fidelity.planar_pattern(src, (5, 3), "noise", name)
                    data = src.getvalue()
                    n = count*(1 if bits == 8 else 2)
                    self.assertEqual(fidelity.raw_size((5, 3), name), n)
                    self.assertEqual(len(data), n)
                    changed = bytearray(data)
                    changed[-1 if bits == 8 else -2] ^= 1
                    result = fidelity.metrics(src, BytesIO(changed), (5, 3), name)
                    self.assertEqual(result["squared_error"], 1)
                    self.assertAlmostEqual(result["psnr_db"], 10*math.log10(count*((1 << bits)-1)**2))
                    self.assertLess(result["ssim"], 1)
                    with self.assertRaises(RuntimeError):
                        fidelity.metrics(src, BytesIO(data[:-1]), (5, 3), name)

    def test_synthetic_low_bits_and_reproducibility(self):
        for pattern in ("noise", "gradient"):
            left, right = BytesIO(), BytesIO()
            for dest in (left, right):
                fidelity.planar_pattern(dest, (65, 67), pattern, "yuv420p10le")
            data = left.getvalue()
            self.assertEqual(data, right.getvalue())
            self.assertEqual(len(data), 2*(65*67 + 2*33*34))
            self.assertLessEqual(max(data[1::2]), 3)
            self.assertEqual(set(v & 3 for v in data[::2]), {0, 1, 2, 3})


@unittest.skipUnless(run.WORKER.is_file() and all(p.is_file() for p in run.RUST_ENCODERS.values()),
                     "build reference and Rust workers")
class PairedEncoding(unittest.TestCase):
    def test_p6_fourth(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "ENCODE_PICTURES", [(129, 97, "noise")]):
            root = Path(folder)
            groups = list(p6.prepare(root, "fourth"))
            self.assertEqual(len(groups), 8)
            for job in groups:
                name, case, _, spec = job
                with self.subTest(name=name):
                    row = p6.measure(root, *job, 1, runs=1)
                    report = json.loads((root / f"{name}-1.json").read_text())
                    self.assertTrue(row["files_identical"] and row["quality_pass"] and row["size_pass"])
                    rgb = spec["input_format"] == "rgb24"
                    ten = spec["input_format"] == "yuv420p10le"
                    self.assertEqual(report["settings"]["nclx"], [1, 13, 0 if rgb else 6, 1])
                    self.assertEqual(report["settings"]["bit_depth"], 10 if ten else 8)
                    if spec["lossless"]:
                        self.assertTrue(row["lossless_pass"] and row["exact"])
                        self.assertEqual(row["max_abs_error"], 0)
                        self.assertEqual(row["ssim"], 1)
                        self.assertIsNone(row["psnr_db"])
                        self.assertIsNone(report["settings"]["quality"])
                    else:
                        self.assertEqual(report["settings"]["quality"], 80)
                        self.assertGreater(row["psnr_db"], 0)
                    sample, = report["rust"]["measurements"][case]
                    trial, = sample["runs"]
                    self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                    self.assertEqual(trial["output_bytes"], row["file_bytes"])
                    self.assertEqual(trial["excluded_output_bytes"], row["file_bytes"])
                    if not rgb and sys.byteorder == "little":
                        # Tight AV1 uses no staging. Odd HEVC pads only luma.
                        scratch = 0 if case == "avif-encode" else 130*98*(2 if ten else 1)
                        self.assertEqual(trial["core_peak_bytes"], scratch+row["file_bytes"])
                        self.assertEqual(trial["working_peak_bytes"], scratch)

    def test_p6_fifth_encode(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "NATIVE_PICTURES", [(65, 67, "noise")]):
            root = Path(folder)
            jobs = list(p6.prepare(root, "fifth-encode"))
            self.assertEqual(len({job[0] for job in jobs}), 24)
            for job in jobs:
                name, case, _, spec = job
                fmt = spec["input_format"]
                with self.subTest(name=name):
                    row = p6.measure(root, *job, 1, runs=1)
                    report = json.loads((root / f"{name}-1.json").read_text())
                    settings = report["settings"]
                    chroma = "400" if fmt.startswith("gray") else fmt[3:6]
                    self.assertEqual(settings["encode_chroma"], chroma)
                    self.assertEqual(settings["bit_depth"], 10 if fmt.endswith("10le") else 8)
                    self.assertEqual(settings["nclx"], [1, 13, 6, 1])
                    self.assertIn(run.PLANE_LABELS[fmt], report["verified"])
                    self.assertTrue(row["files_identical"] and row["quality_pass"] and row["size_pass"])
                    self.assertEqual(row["pixel_format"], fmt)
                    if spec["lossless"]:
                        self.assertTrue(row["lossless_pass"] and row["exact"])
                        self.assertEqual(row["max_abs_error"], 0)
                        self.assertIsNone(row["psnr_db"])
                        self.assertEqual(row["ssim"], 1)
                    else:
                        self.assertGreater(row["psnr_db"], 0)
                    sample, = report["rust"]["measurements"][case]
                    self.assertEqual(sample["input_bytes"], fidelity.raw_size((65, 67), fmt))
                    if case == "avif-encode" and sys.byteorder == "little":
                        self.assertEqual(row["rust_peak_bytes"], row["file_bytes"])
                    if case == "heic-encode":
                        # Both axes grow. For 422 even the chroma needs an
                        # extra row. With x265 copy mode this input can be
                        # released before the complete file is allocated.
                        staged = fidelity.raw_size((66, 68), fmt)
                        peak = max(staged, row["file_bytes"])
                        version = re.match(r"(\d+)\.(\d+)", report["versions"]["rust_x265"])
                        if version and tuple(map(int, version.groups())) >= (3, 5):
                            self.assertEqual(row["rust_peak_bytes"], peak)
                        else:
                            self.assertIn(row["rust_peak_bytes"], (peak, staged + row["file_bytes"]))

    def test_p6_eighth_encode(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "NATIVE_PICTURES", [(65, 67, "noise")]):
            root = Path(folder)
            jobs = list(p6.prepare(root, "eighth-encode"))
            self.assertEqual({(case, s["path"], s["input_format"], s["lossless"]) for _, case, _, s in jobs},
                             {(case, path, fmt, lossless) for case, path in (
                                 ("avif-encode", "read-only"), ("heic-encode", "read-only"),
                                 ("heic-encode", "in-place"))
                              for fmt in ("gray12le", "yuv420p12le", "yuv422p12le", "yuv444p12le")
                              for lossless in (False, True)})
            for job in jobs:
                name, case, _, spec = job
                fmt = spec["input_format"]
                with self.subTest(name=name):
                    row = p6.measure(root, *job, 1, runs=1)
                    report = json.loads((root / f"{name}-1.json").read_text())
                    self.assertEqual(report["settings"]["bit_depth"], 12)
                    self.assertEqual(report["settings"]["nclx"], [1, 13, 6, 1])
                    self.assertIn(run.PLANE_LABELS[fmt], report["verified"])
                    self.assertIn("FFmpeg/" + fidelity.DECODERS[case], report["verified"])
                    self.assertTrue(row["files_identical"] and row["quality_pass"] and row["size_pass"])
                    self.assertEqual(row["pixel_format"], fmt)
                    reference, = report["measurements"][case]
                    sample, = report["rust"]["measurements"][case]
                    self.assertEqual(sample["reconstruction"], reference["reconstruction"])
                    self.assertEqual(sample["input_bytes"], fidelity.raw_size((65, 67), fmt))
                    trial, = sample["runs"]
                    self.assertEqual(trial["output_bytes"], row["file_bytes"])
                    self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                    if spec["path"] == "in-place":
                        capacity = fidelity.raw_size((66, 68), fmt)
                        self.assertEqual(row["caller_buffer_bytes"], capacity)
                        self.assertEqual(row["caller_extra_bytes"], capacity - sample["input_bytes"])
                        self.assertGreaterEqual(row["buffer_setup_ms"], 0)
                    else:
                        self.assertEqual(row["caller_buffer_bytes"], 0)
                    if spec["lossless"]:
                        self.assertTrue(row["lossless_pass"] and row["exact"])
                        self.assertEqual((row["max_abs_error"], row["ssim"], row["psnr_db"]), (0, 1, None))
                    else:
                        self.assertGreater(row["psnr_db"], 0)

    def test_local_raw_and_validation(self):
        with tempfile.TemporaryDirectory() as folder:
            frame = Path(folder) / "private-input.yuv"
            output = Path(folder) / "report.json"
            command = [sys.executable, run.__file__, "--compare-rust", "--case", "heic-encode",
                       "--warmup", "0", "--runs", "1", "--raw-input", frame, "--size", "5x3",
                       "--input-format", "yuv420p10le", "--lossless", "--output", output]
            with frame.open("wb") as dest:
                fidelity.planar_pattern(dest, (5, 3), "noise", "yuv420p10le")
            good = frame.read_bytes()
            for data, extra in ((good[:-1], []), (good[:-1] + b"\x04", []), (good, ["--quality", "100"])):
                frame.write_bytes(data)
                result = subprocess.run([*command, *extra], capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn(frame.name.encode(), result.stdout+result.stderr)
                self.assertFalse(output.exists())
            subprocess.run(command, capture_output=True, check=True)
            self.assertNotIn(frame.name, output.read_text())
            report = json.loads(output.read_text())
            self.assertTrue(report["comparison"]["heic-encode"]["lossless_pass"])
