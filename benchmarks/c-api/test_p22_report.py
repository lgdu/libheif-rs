# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p22_report import ARCHES, PANELS, canonical, snapshot


class CandidateReports(unittest.TestCase):
    def test_reviewed_pair_and_reordered_rows(self):
        first, second = ARCHES
        for name in PANELS:
            with self.subTest(name=name):
                a = canonical(first, name, snapshot(first, name))
                b = canonical(second, name, snapshot(second, name)[::-1])
                self.assertEqual(a, b)

    def test_reject_duplicates_and_changed_observations(self):
        for name, field in (
            ("packets", "packet_digest"),
            ("presentation", "pcm_sha256"),
            ("p222-reader", "arch"),
            ("p222-frames", "retry_duration"),
            ("p223-alpha", "rgba16_sha256"),
        ):
            with self.subTest(name=name):
                rows = snapshot("aarch64", name)
                with self.assertRaises(ValueError):
                    canonical("aarch64", name, rows[1:] + rows[1:2])
                rows[-1][field] = "changed"
                with self.assertRaises(ValueError):
                    canonical("aarch64", name, rows)

    def test_codec_specific_pcm_baseline(self):
        with self.assertRaises(ValueError):
            canonical("aarch64", "presentation", snapshot("x86_64", "presentation"))
