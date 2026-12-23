# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import index


class IndexBenchmark(unittest.TestCase):
    def test_signatures_and_measurement_modes(self):
        self.assertEqual(index.expected("linked"), [1, 2, 1, 0, 0, 0, 0, 2, 1, 1, 1, 0])
        self.assertEqual(index.expected("many")[:2], [999, 1000])
        for output, heap in [
            ("12 0 0 1 1 1 0 0 0 0", True),   # uninstrumented heap
            ("12 6 1 1 1 1 0 0 0 0", False),  # instrumented timing
            ("12 6 1 1 1 1 0 1 0 0", True),   # unexpected alpha
            ("12 6 1 1 1 1", True),           # incomplete
        ]:
            with patch.object(subprocess, "check_output", return_value=output):
                with self.assertRaises(ValueError):
                    index.measure(["worker"], "single", heap)

    def test_median_time_and_maximum_live_heap_are_separate(self):
        rows = [dict(reference_total_ns=t, rust_total_ns=1000,
                     reference_peak_bytes=100, rust_peak_bytes=p)
                for t, p in [(2100, 20), (1800, 70), (2000, 21)]]
        result = index.summarize(rows, 4)
        self.assertEqual(result["reference_us"], 0.5)
        self.assertEqual(result["speedup"], 2)
        self.assertTrue(result["passed"])
        rows[1]["rust_peak_bytes"] += 1
        self.assertFalse(index.summarize(rows, 4)["passed"])

    @unittest.skipUnless((index.BENCH / "index-time-worker").is_file(),
                         "build the pinned reference with benchmarks/libheif/build.sh")
    def test_inventory_matches_without_decoding(self):
        with TemporaryDirectory() as directory:
            for codec in ("avif", "heic"):
                subprocess.run([index.worker(codec), "generate", directory], check=True)
                for case in index.CASES:
                    with self.subTest(codec=codec, case=case):
                        file = Path(directory) / f"{case}.{codec}"
                        index.paired(file, 2, reverse=False)
