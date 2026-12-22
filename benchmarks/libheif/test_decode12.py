# SPDX-License-Identifier: LGPL-3.0-or-later
"""12-bit plane contracts using generated pictures only."""
from contextlib import redirect_stderr
from io import BytesIO, StringIO
import math
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import fidelity
import run


FORMATS = {
    # Wire layout, display label, sample count for a visible 5x3 picture.
    "gray12le": (3, "Y12", 15),
    "yuv420p12le": (0, "I012", 27),
    "yuv422p12le": (2, "I212", 33),
    "yuv444p12le": (1, "I412", 45),
}


class TwelveBitFormats(unittest.TestCase):
    def test_visible_sample_counts_and_low_bits(self):
        for fmt, (layout, label, samples) in FORMATS.items():
            with self.subTest(fmt=fmt):
                self.assertEqual(run.PLANE_FORMATS[12, layout], fmt)
                self.assertEqual(run.PLANE_LABELS[fmt], label)
                self.assertEqual(fidelity.raw_size((5, 3), fmt), 2*samples)
                generated = BytesIO()
                fidelity.planar_pattern(generated, (5, 3), "gradient", fmt)
                data = generated.getvalue()
                self.assertEqual(len(data), 2*samples)
                self.assertEqual(max(data[1::2]), 15)
                changed = bytearray(data)
                changed[-2] ^= 1
                score = fidelity.metrics(generated, BytesIO(changed), (5, 3), fmt)
                self.assertEqual(score["squared_error"], 1)
                self.assertAlmostEqual(score["psnr_db"], 10*math.log10(samples * 4095**2))
                self.assertFalse(score["exact"])

    def test_unsupported_native_encoding_is_not_exposed(self):
        for fmt in ("gray16le", "yuv420p12be", "yuv422p14le", "yuv444p9le"):
            self.assertNotIn(fmt, fidelity.ENCODE_FORMATS)
            with self.assertRaisesRegex(RuntimeError, "unsupported encoder input"):
                run.encode_mode(SimpleNamespace(input_format=fmt))
            for case in run.RUST_ENCODERS:
                command = ["run.py", "--synthetic", "65x67", "--compare-rust", "--case", case,
                           "--input-format", fmt]
                with self.subTest(fmt=fmt, case=case), patch.object(sys, "argv", command), \
                        redirect_stderr(StringIO()) as errors, self.assertRaises(SystemExit):
                    run.arguments()
                self.assertIn("--input-format", errors.getvalue())
