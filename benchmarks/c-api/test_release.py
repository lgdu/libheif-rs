# SPDX-License-Identifier: LGPL-3.0-or-later
from collections import Counter
import unittest

from release_report import ARCHES, DOCS, read, verify_rgb


class NativeReports(unittest.TestCase):
    def setUp(self):
        self.timings = read(DOCS/'p13-rgb8.csv')

    def test_call_report_client_names(self):
        from p134_calls import client_name
        self.assertEqual(client_name("tmp123/relations"), "relation_cases/relations")
        self.assertEqual(client_name("tmp456/consumer"), "relation_cases/consumer")
        self.assertEqual(client_name("p134-tracks/cxx"), "p134-tracks/cxx")
        self.assertEqual(client_name("tmp123/other"), "tmp123/other")

    def test_both_linux_panels_are_complete(self):
        self.assertEqual(len(self.timings), 32)
        for arch in ARCHES:
            verify_rgb(arch, [row for row in self.timings if row['arch'] == arch])
        native = read(DOCS/'p13-native.csv')
        self.assertEqual([row['arch'] for row in native], list(ARCHES))
        for row in native:
            self.assertEqual([int(row[k]) for k in ('exports', 'heic', 'avif', 'exact',
                                                    'both_rejected', 'only_rust', 'frames')],
                             [466, 106, 251, 350, 6, 1, 119])
        controls = read(DOCS/'p13-quality.csv')
        self.assertEqual(Counter((r['arch'], r['codec'], r['sources']) for r in controls),
                         Counter((a, c, s) for a in ARCHES for c in ('heic', 'avif')
                                 for s in ('synthetic', 'public')))
        for row in controls:
            count = 8 if row['sources'] == 'public' else 21
            for field in ('cases', 'equal_pixels', 'equal_mdat', 'equal_files'):
                self.assertEqual(int(row[field]), count)
            self.assertEqual(row['original_bytes'], row['rust_bytes'])

    def test_reject_incomplete_or_mismatched_panel(self):
        rows = [r for r in self.timings if r['arch'] == ARCHES[0]]
        for invalid in (rows[1:], rows + rows[:1]):
            with self.assertRaises(ValueError):
                verify_rgb(ARCHES[0], invalid)
        for field, value in [('arch', ARCHES[1]), ('rust_median_ns', 'nan'), ('original_peak_kib', '0'),
                             ('rgb_sha256', '0'*64), ('width', '0'), ('cpus', '3')]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                verify_rgb(ARCHES[0], [{**rows[0], field: value}, *rows[1:]])

    def test_fma_replay_is_separate(self):
        rows = read(DOCS/'p13-rounding.csv')
        self.assertEqual([r['arch'] for r in rows], list(ARCHES))
        for r in rows:
            self.assertEqual(int(r['channels']), 1280*854*3)
            self.assertEqual((int(r['changed']), int(r['max_abs'])), (35, 1))
            self.assertNotEqual(r['reference_sha256'], r['fused_sha256'])
        self.assertEqual(rows[0]['fused_sha256'], rows[1]['fused_sha256'])
