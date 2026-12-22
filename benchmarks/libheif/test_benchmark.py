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
            "target_total_ms": 4, "target_peak_rss_mib": 14,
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
        self.assertEqual(data["versions"]["libheif"], "1.23.7")
        for codec in ("x265", "libde265", "aom", "dav1d", "dav1d_runtime"):
            self.assertTrue(data["versions"][codec])
        self.assertEqual(set(data["summary"]), set(run.CASES))
        for case in run.CASES:
            sample, = data["measurements"][case]
            self.assertEqual((sample["width"], sample["height"]), self.size)
            self.assertEqual(len(sample["runs"]), 2)
            for trial in sample["runs"]:
                for field in ("elapsed_ns", "peak_rss_kib", "output_bytes"):
                    self.assertGreater(trial[field], 0)
                if case.endswith("-decode"):
                    self.assertEqual(trial["output_bytes"], 129 * 97 * 3)
            self.assertEqual(data["summary"][case], run.summarize([sample]))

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
