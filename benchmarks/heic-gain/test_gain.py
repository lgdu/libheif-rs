# SPDX-License-Identifier: LGPL-3.0-or-later
"""Fast checks for the gain benchmark. No external images or codecs."""
import unittest

import numpy as np

from inspect_gain import boxes
from run import aggregate, arrays, metric, synthetic, target


class GainBenchTest(unittest.TestCase):
    def test_timed_median_peak_and_thresholds(self):
        trials = []
        for engine, ns, peak in [('A', [9, 10, 14, 15], [100, 100, 100, 110]),
                                 ('D', [3, 4, 8, 100], [77, 70, 70, 70])]:
            for time, rss in zip(ns, peak):
                trials.append(dict(arch='aarch64', threads=2, case='S', op='encode',
                                   q=90, engine=engine, ns=time, kib=rss))
        score, = aggregate(trials)
        self.assertEqual(score['speed'], 2.0)
        self.assertEqual(score['D_mib'], 77/1024)
        self.assertTrue(score['both'])
        trials[-1]['kib'] = 78
        score, = aggregate(trials)
        self.assertTrue(score['time_pass'])
        self.assertFalse(score['both'])
        trials[6]['ns'] = 9
        self.assertFalse(aggregate(trials)[0]['time_pass'])

    def test_black_white_and_half_headroom(self):
        a = np.zeros((4, 4, 3), dtype=np.uint8)
        g = np.zeros((2, 2, 1), dtype=np.uint8)
        self.assertTrue((target(a, g) == 0).all())
        a.fill(255)
        np.testing.assert_allclose(target(a, g), 32768, atol=1)
        g.fill(255)
        np.testing.assert_array_equal(target(a, g), np.full_like(a, 65535, dtype='<u2'))

    def test_gain_interpolates_samples_before_the_exponential(self):
        a = np.zeros((4, 4, 3), dtype=np.uint8)
        g = np.array([[[0], [255]], [[0], [255]]], dtype=np.uint8)
        expected = np.floor((2**np.array([0, .25, .75, 1])-1)*65535/128+.5)
        np.testing.assert_allclose(target(a, g)[1, :, 0], expected, atol=1)
        np.testing.assert_array_equal(target(a, g), target(a, np.repeat(g, 3, axis=2)))

    def test_gain_texture_and_metric(self):
        pixels, texture = arrays(synthetic(), 512, 384, 3)
        self.assertEqual(pixels.shape, (384, 512, 3))
        self.assertEqual(texture.shape, (192, 256, 3))
        self.assertEqual(metric(texture, texture, 255), (0., None))
        u = np.array([255, 0], dtype=np.uint8)
        self.assertEqual(metric(u, u[::-1], 255), (255., 0.))

    def test_invalid_box_length(self):
        for b in [bytes(8), b'\x00\x00\x00\x0cftyp']:
            with self.assertRaises(AssertionError):
                list(boxes(b))
