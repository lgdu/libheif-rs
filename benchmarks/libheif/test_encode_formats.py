# SPDX-License-Identifier: LGPL-3.0-or-later
"""P6 encode input contracts, fidelity and paired worker checks."""
from io import BytesIO
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import fidelity
import p6
import run


class PlanarMetrics(unittest.TestCase):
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
                    if not rgb and sys.byteorder == "little":
                        # Tight AV1 uses no staging. Odd HEVC pads only luma.
                        scratch = 0 if case == "avif-encode" else 130*98*(2 if ten else 1)
                        self.assertEqual(trial["core_peak_bytes"], scratch+row["file_bytes"])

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
