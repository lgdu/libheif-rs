# SPDX-License-Identifier: LGPL-3.0-or-later
"""Packed 16-bit words, full-bit-depth output and benchmark contracts."""

from contextlib import redirect_stderr
from io import StringIO
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_wide
import p6
import run


class WideProtocol(unittest.TestCase):
    def test_invalid_wide_options(self):
        command = ["run.py", "--synthetic", "65x67", "--wide-rgb", "rgba-le"]
        paired = ["--compare-rust", "--case", "avif-decode"]
        for options in ([], ["--compare-rust"], ["--case", "avif-decode"],
                        ["--compare-rust", "--case", "heic-encode"],
                        paired + ["--planar"], paired + ["--planar-into"],
                        paired + ["--borrowed"], paired + ["--in-place"]):
            with self.subTest(options=options), patch.object(sys, "argv", command + options), \
                    redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
                run.arguments()
            self.assertEqual(error.exception.code, 2)

    def test_packed_words_and_alpha(self):
        le = bytes([1, 0, 0, 1, 4, 2, 255, 3])
        be = bytes([0, 1, 1, 0, 2, 4, 3, 255])
        self.assertEqual(check_wide.validate(be, (1, 1), "rgba-be", 10), le)
        for broken in (le[:-1], le + bytes(1), bytes([0, 4]) + le[2:], le[:-2] + bytes([254, 3])):
            with self.subTest(broken=broken), self.assertRaises(RuntimeError):
                check_wide.validate(broken, (1, 1), "rgba-le", 10)


@unittest.skipUnless(run.WORKER.is_file() and all(p.is_file() for p in run.RUST_DECODERS.values()),
                     "build reference and Rust decoders")
class WideDecoding(unittest.TestCase):
    def test_ninth_output_order_and_depth(self):
        fixtures = (
            (("yuv420p",), ((65, 67, "gradient"),)),
            (("yuv422p10le",), ((64, 66, "limited"),)),
            (("gray12le", "yuv444p12le"), ((65, 67, "noise"),)),
        )
        with tempfile.TemporaryDirectory() as folder, patch.object(p6, "WIDE_INPUTS", fixtures):
            root = Path(folder)
            jobs = list(p6.prepare(root, "ninth-decode"))
            self.assertEqual(len(jobs), 32)
            for i in range(0, len(jobs), 4):
                group = jobs[i:i+4]
                self.assertEqual(len({spec["sha256"] for *_, spec in group}), 1)
                self.assertEqual([options[2:] for _, _, options, _ in group],
                                 [["--wide-rgb", mode] for mode in ("rgb-le", "rgb-be", "rgba-le", "rgba-be")])
                # Switch channel counts between the codecs for each source.
                offset = 2 if group[0][1] == "heic-decode" else 0
                job = group[(offset + i // 4) % 4]
                name, case, _, spec = job
                mode = spec["path"]
                with self.subTest(name=name):
                    row = p6.measure(root, *job, 1, runs=1)
                    report = json.loads((root / f"{name}-1.json").read_text())
                    self.assertEqual(report["scope"], f"{case[:4]}-{mode}-core-comparison")
                    self.assertEqual(report["verified"], ["RGB8", run.PLANE_LABELS[spec["format"]], "NCLX", mode])
                    self.assertEqual(row["output_bit_depth"], max(10, spec["bit_depth"]))
                    expected = spec["width"] * spec["height"] * (8 if mode.startswith("rgba") else 6)
                    self.assertEqual(row["output_bytes"], expected)
                    rust, = report["rust"]["measurements"][case]
                    trial, = rust["runs"]
                    self.assertEqual(trial["core_ns"] + trial["native_ns"], trial["operation_ns"])
                    self.assertEqual(trial["output_bytes"], expected)
                    self.assertEqual(trial["excluded_output_bytes"], expected)
                    self.assertGreaterEqual(trial["core_peak_bytes"], expected)
