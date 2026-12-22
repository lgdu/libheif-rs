# SPDX-License-Identifier: LGPL-3.0-or-later
"""Synthetic checks for the optional HEIC 4:4:4 diagnostic."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from itertools import product
import unittest
from unittest.mock import patch

import check_heic444 as diagnostic
import run


class Heic444Sweep(unittest.TestCase):
    def test_twelve_bit_differences_are_sample_counts(self):
        header = run.PLANE_HEADER.pack(1, 13, 6, 1, 12, 1)
        decoded = bytes.fromhex("ff0f 0000 0000 0000 0000 0000")
        independent = bytes.fromhex("0000 0000 0100 0001 0000 0000")
        result = diagnostic.differences(header + decoded, independent, (2, 1), "yuv444p12le")
        self.assertFalse(result["ffmpeg_identical"])
        self.assertEqual([result[p + "_max_abs"] for p in "yuv"], [4095, 256, 0])
        self.assertEqual([result[p + "_mismatch_pixels"] for p in "yuv"], [1, 2, 0])

    def test_sweep_keeps_default_and_reports_any_disagreement(self):
        formats = ("yuv444p", "yuv444p10le", "yuv444p12le")

        def check(args, size):
            seen.append((size, args.pattern, args.input_format, args.quality))
            return {"files_identical": True, "native_identical": True,
                    "ffmpeg_identical": args.input_format != "yuv444p12le" or args.quality != 100}

        for flags, fmts, qualities, status in [
            ([], formats[:2], (0, 10, 20, 80), 0),
            (["--sweep"], formats, range(101), 1),
        ]:
            seen = []
            with patch("sys.argv", ["check_heic444.py", *flags]), \
                    patch.object(diagnostic, "versions", return_value={}), \
                    patch.object(diagnostic, "check", check), \
                    redirect_stdout(StringIO()), redirect_stderr(StringIO()):
                self.assertEqual(diagnostic.main(), status)
            self.assertCountEqual(seen, product(((5, 3), (129, 97)), ("gradient", "noise"), fmts, qualities))
