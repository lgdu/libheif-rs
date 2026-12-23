# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline checks for alpha-libavif.py's independent reconstruction."""
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch

import numpy as np

oracle = runpy.run_path(str(Path(__file__).with_name('alpha-libavif.py')))


class AlphaReference(unittest.TestCase):
    def test_native_rgba16_coverage_comes_from_the_tone_mapped_output(self):
        # At code 820 the reference passes through a float and rounds to
        # 52531. Reconstructing the alpha plane as an integer yields 52530.
        header = b'1 1 1 1 3 0 ' + b'0 0 1 0 0 '*3 + b'1 2 16 10\n'
        base = np.array([1, 2, 3, 820], dtype=np.uint16)
        hdr = np.array([4, 5, 6, 52531], dtype=np.uint16)
        data = header + base.tobytes() + bytes(range(6)) + hdr.tobytes() + bytes([7, 8, 9])
        with patch('subprocess.check_output', return_value=data):
            _, rgb, gain, nearest, result, scaled = oracle['native']('reader', 'file')
        np.testing.assert_array_equal(rgb[0, 0], base)
        np.testing.assert_array_equal(gain[0, 0], [0, 1, 2])
        np.testing.assert_array_equal(nearest[0, 0], [3, 4, 5])
        np.testing.assert_array_equal(result[0, 0], hdr)
        np.testing.assert_array_equal(scaled[0, 0], [7, 8, 9])

    def test_reverse_gain_at_pixel_centres_and_two_output_scales(self):
        # A 2x1 gain over a 4x3 black base has different scales on each
        # axis. A nonzero offset exposes the gain and inverse gamma.
        params = [3, 0] + [0, 1, 0.5, 1/8, 0]*3 + [1, 2, 16, 10]
        base = np.zeros((3, 4, 3), dtype=np.uint16)
        gain = np.array([[[0]*3, [255]*3]], dtype=np.uint8)
        for scale in (1, 2):
            expected = [round(65535/scale/8*2**(-2*x*x/3)) for x in (0, .25, .75, 1)]
            result = oracle['reconstruct'](base, gain, params, scale)
            np.testing.assert_array_equal(result, np.broadcast_to(np.array(expected)[None, :, None], base.shape))

    def test_pq_peak_clips_to_full_scale(self):
        params = [3, 0] + [0, 0, 1, 0, 0]*3 + [1, 2, 16, 10]
        base = np.full((1, 1, 3), 1023, dtype=np.uint16)
        gain = np.zeros((1, 1, 3), dtype=np.uint8)
        result = oracle['reconstruct'](base, gain, params)
        np.testing.assert_array_equal(result, np.full_like(base, 65535))

    def test_differences_are_signed_before_taking_absolute_value(self):
        row = {}
        a = np.array([0, 65535, 1], dtype=np.uint16)
        b = np.array([65535, 65535, 0], dtype=np.uint16)
        oracle['compare'](row, 'test', a, b)
        self.assertEqual(row, dict(test_max=65535, test_diff=2, test_mae=65536/3))


if __name__ == '__main__':
    unittest.main()
