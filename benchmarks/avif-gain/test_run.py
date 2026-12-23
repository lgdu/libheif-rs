# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check AVIF gain measurements and the independent HDR reference without codecs."""
import math
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

import numpy as np

from inspect_gain import boxes
from stages import trial, summarize
from transparent import verify
from run import Bench, aggregate, arrays, metric, target


class Measurements(unittest.TestCase):
    def test_transparent_checks_coverage_and_output_stride(self):
        image = bytes(8) + bytes(6) + b'\xff\xff'
        bench = Bench.__new__(Bench)
        bench.arch, bench.threads, bench.rounds = 'aarch64', 2, 1
        bench.trials, bench.out = [], Path('.')
        bench.call = Mock(side_effect=[(image, 0), (image[:-1]+b'\x00', 0)])
        with self.assertRaises(ValueError):
            verify(bench, 'A', Path('alpha.avif'), 2, 1)
        bench.call = Mock(return_value=(b'2 1 16 100', 42))
        with patch('run.write'), patch('builtins.print'):
            bench.timed('A', Path('alpha.avif'), 2, 1, q='', alpha=True)
        self.assertTrue(all(c.args[-1] == 'display-rgba-time' for c in bench.call.call_args_list))
        self.assertEqual(len(bench.trials), 2)

    def test_stages_exclude_double_counting_and_keep_the_median_trial(self):
        rows = [trial(f'8 2 {total} 90 {codec} {pixel} 10 10', 8)
                for total, codec, pixel in [(120, 60, 40), (100, 70, 10), (150, 100, 30)]]
        self.assertAlmostEqual(summarize(rows)['dav1d_pct'], 50.)
        self.assertAlmostEqual(summarize(rows[:2])['dav1d_pct'], 6500 / 110)
        with self.assertRaises(ValueError):
            trial('8 2 100 90 70 10 20 1', 8)

    def test_medians_and_separate_process_peaks(self):
        rows = []
        # Extreme times should not affect the medians. The engine peaks
        # intentionally occur in different rounds.
        for engine, times, rss in [('A', [15, 8, 9, 11], [99, 100, 99, 99]),
                                   ('D', [6, 4, 100, 1], [60, 61, 69, 70])]:
            for ms, mib in zip(times, rss):
                rows.append(dict(arch='aarch64', threads=2, case='S', op='decode', q=90,
                                 engine=engine, ns=str(ms*1_000_000), kib=str(mib*1024)))
        score, = aggregate(rows)
        self.assertEqual((score['A_ms'], score['D_ms']), (10, 5))
        self.assertEqual((score['A_mib'], score['D_mib']), (100, 70))
        self.assertEqual(score['speed'], 2)
        self.assertAlmostEqual(score['saving'], .30)
        self.assertTrue(score['both'])

    def test_thresholds_are_inclusive_and_independent_for_each_budget(self):
        rows = []
        for threads, extra_ns, extra_kib in [(1, 0, 0), (2, 1, 0), (3, 0, 1), (4, 1, 1)]:
            group = dict(arch='x86_64', threads=threads, case='T', op='decode', q=90)
            rows.append(dict(group, engine='A', ns=10_000_000, kib=90*1024))
            rows.append(dict(group, engine='D', ns=5_000_000+extra_ns, kib=63*1024+extra_kib))
        flags = {s['threads']: (s['time_pass'], s['memory_pass'], s['both'])
                 for s in aggregate(rows)}
        self.assertEqual(flags, {1: (True, True, True), 2: (False, True, False),
                                 3: (True, False, False), 4: (False, False, False)})

    def test_two_warmups_then_alternating_decode_trials(self):
        # Avoid host probing, disk I/O, and external processes.
        bench = Bench.__new__(Bench)
        bench.arch, bench.threads, bench.rounds = 'aarch64', 1, 12
        bench.trials, bench.out = [], Path('.')
        bench.call = Mock(side_effect=[(f'2 2 24 {i}'.encode(), i) for i in range(1, 29)])
        with patch('run.write'), patch('builtins.print'):
            bench.timed('S', Path('sample.avif'), 2, 2)
        self.assertEqual(''.join(c.args[0] for c in bench.call.call_args_list), 'ADDA'*7)
        self.assertTrue(all(c.args[1:] == ('decode', Path('sample.avif'), 'display-time')
                            for c in bench.call.call_args_list))
        self.assertEqual([r['ns'] for r in bench.trials], list(range(5, 29)))
        self.assertEqual([r['round'] for r in bench.trials], [i//2+1 for i in range(24)])


class Reconstruction(unittest.TestCase):
    def test_srgb_transfer_and_one_stop_display(self):
        # 10 and 11 straddle the sRGB linear toe. SDR white maps to half scale.
        gray = np.array([[0, 10], [11, 128]], dtype=np.uint8)
        base = np.repeat(gray[..., None], 3, axis=2)
        gain = np.zeros((1, 1, 1), dtype=np.uint8)
        hdr = target(base, gain)
        self.assertEqual(hdr.dtype, np.dtype('<u2'))
        np.testing.assert_array_equal(hdr[..., 0], [[0, 99], [110, 7073]])
        base.fill(255)
        np.testing.assert_allclose(target(base, gain), 32768, atol=1)
        gain.fill(255)
        np.testing.assert_array_equal(target(base, gain), 65535)

    def test_bilinear_sample_interpolation_precedes_exponentiation(self):
        base = np.zeros((4, 4, 3), dtype=np.uint8)
        gain = np.array([[[0], [0]], [[0], [255]]], dtype=np.uint8)
        # Only the lower-right texel is nonzero. Its separable weights
        # include clamped edges and the two interior pixel centers.
        weights = [0, .25, .75, 1]
        expected = [[round((2**(x*y)-1)*65535/128) for x in weights] for y in weights]
        hdr = target(base, gain)
        np.testing.assert_array_equal(hdr[..., 0], expected)
        np.testing.assert_array_equal(hdr, target(base, np.repeat(gain, 3, axis=2)))

    def test_three_channel_gain_in_source_primaries(self):
        # Boosting red alone on black activates only the red offset.
        # BT.2020 output is the red column of the conversion matrix / 128.
        base = np.zeros((2, 2, 3), dtype=np.uint8)
        gain = np.array([[[255, 0, 0]]], dtype=np.uint8)
        np.testing.assert_array_equal(target(base, gain)[0, 0], [321, 35, 8])

    def test_raw_layout_and_unsigned_errors(self):
        for channels in (1, 3):
            rgb, gain = arrays(bytes(range(12+channels)), 2, 2, channels)
            self.assertEqual(rgb.shape, (2, 2, 3))
            self.assertEqual(gain.shape, (1, 1, channels))
            self.assertEqual(gain[0, 0, 0], 12)
        values = np.array([0, 65535], dtype='<u2')
        self.assertEqual(metric(values, values, 65535), (0, None))
        mae, psnr = metric(values, np.full_like(values, 65535), 65535)
        self.assertEqual(mae, 65535/2)
        self.assertAlmostEqual(psnr, 10*math.log10(2))

    def test_invalid_box_sizes(self):
        for data in (bytes(8), b'\x00\x00\x00\x0cftyp'):
            with self.assertRaises(AssertionError):
                list(boxes(data))


if __name__ == '__main__':
    unittest.main()
