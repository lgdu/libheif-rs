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

    def test_p24_updates_only_verified_imported_writes(self):
        name = "p222-references"
        for arch in ARCHES:
            rows = snapshot(arch, name, p24=True)
            canonical(arch, name, rows, p24=True)
            with self.assertRaises(ValueError):
                canonical(arch, name, rows)
            with self.assertRaises(ValueError):
                canonical(arch, name, snapshot(arch, name), p24=True)
            for row in rows:
                if row["imported_write"]:
                    original = row["imported_write"]
                    row["imported_write"] = "0/0" if original == "4/0" else "4/0"
                    with self.assertRaises(ValueError):
                        canonical(arch, name, rows, p24=True)
                    row["imported_write"] = original

    def test_codec_specific_pcm_baseline(self):
        with self.assertRaises(ValueError):
            canonical("aarch64", "presentation", snapshot("x86_64", "presentation"))
