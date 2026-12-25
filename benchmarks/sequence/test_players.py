# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the presentation oracle without downloading any samples or loading codecs."""
from fractions import Fraction as F
import unittest

from players import PLANS, compare, expected


class PlaybackTests(unittest.TestCase):
    def test_empty_edits_do_not_generate_or_extend_frames(self):
        frames, duration = expected(list(range(17)), F(1, 25), *PLANS['combined'])
        self.assertEqual(duration, F(2, 5))
        self.assertEqual([row[0] for row in frames], [2, 3, 4, 8, 9, 10]*2)
        self.assertEqual([row[1]*25 for row in frames],
                         [2, 3, 4, 7, 8, 9, 12, 13, 14, 17, 18, 19])
        self.assertEqual([r[3] for r in frames], [0]*6 + [1]*6)
        self.assertTrue(all(r[2] == F(1, 25) for r in frames))
        self.assertEqual(compare(frames, frames), ['exact', 12, F(2, 25), F(6, 25)])
        durations = [(p, None, dt) for p, _, dt, _, _ in frames]
        self.assertEqual(compare(durations, frames)[0], 'gap-unreported')

    def test_sample_start_is_not_a_presentation_delay(self):
        frames, duration = expected(list(range(48)), F(1, 25), *PLANS['start'])
        self.assertEqual((frames[0][0], frames[0][1], duration), (3, 0, F(6, 25)))
        with self.assertRaises(ValueError):
            expected(list(range(8)), F(1, 25), *PLANS['start'])

    def test_unbounded_replay_has_a_finite_observation_window(self):
        frames, duration = expected(['a', 'b'], F(1, 3), 0, [])
        self.assertEqual((len(frames), duration, frames[-1][1]), (6, F(2, 3), F(5, 3)))
        self.assertEqual(compare(frames[:2], frames)[0], 'count')
        self.assertEqual(compare(frames[::-1], frames)[0], 'pixels/order')
        self.assertEqual(compare([], frames, 'no-stream'), ['no-stream', 0, None, None])

    def test_only_clock_rounding_is_tolerated(self):
        a = [('a', F(1, 3), F(1, 3))]
        b = [('a', F(333333333, 10**9), F(333333333, 10**9))]
        self.assertEqual(compare(b, a)[0], 'timing')
        self.assertEqual(compare(b, a, tolerance=F(1, 10**9))[0], 'exact')
        self.assertEqual(compare([('a', 0, F(1, 3))], a, tolerance=F(1, 10**9))[0], 'timing')
