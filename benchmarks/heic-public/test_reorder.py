# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline checks for the P10.7 timeline and its independent evidence."""
from collections import Counter, defaultdict
import csv
import unittest

import reorder


class ReorderEvidence(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with reorder.BASELINE.open(encoding='utf-8', newline='') as f:
            cls.rows = list(csv.DictReader(f))
        cls.groups = defaultdict(list)
        for r in cls.rows:
            cls.groups[r['case']].append(r)

    def test_counts_and_original_missing_frames(self):
        expected = dict(C041=8, anim=17, closed=12, open=12, radl=12, variable=12,
                        cuts=10, **{'false-sync': 12, 'three-track': 12, 'three-cuts': 11})
        self.assertEqual(Counter(r['case'] for r in self.rows), expected)
        self.assertEqual(sum(r['libheif_index'] == 'missing' for r in self.rows), 10)
        self.assertEqual(sum(r['restart'] != '0' for r in self.rows), 34)
        self.assertEqual(sum(r['declared'] != r['restart'] for r in self.rows), 2)
        for name, group in self.groups.items():
            n = len(group)
            self.assertEqual([int(x['index']) for x in group], list(range(n)))
            for row in group:
                self.assertEqual(row['threads_1_4_suffix_equal'], 'True')
                self.assertEqual(row['libheif_end'], 'eof' if name in ('anim', 'C041') else 'decoder-error')
                self.assertGreater(int(row['duration']), 0)
                self.assertLess(int(row['sample']), int(row['input_end']))
                self.assertRegex(row['planes_sha256'], '^[0-9a-f]{64}$')
        for name, indices in [('closed', [7, 11]), ('radl', [4, 11]), ('open', [11])]:
            self.assertEqual([int(r['index']) for r in self.groups[name]
                              if r['libheif_index'] == 'missing'], indices)

    def test_public_reference_prefix_and_auxiliary_binding(self):
        for i, r in enumerate(self.groups['C041']):
            self.assertEqual((int(r['sample']), int(r['libheif_index'])), (i+1, i+1))
            self.assertEqual((int(r['dts']), int(r['cts']), int(r['pts'])),
                             (100*(i+1), 100*(i+1), 100*i))
        for i, r in enumerate(self.groups['anim']):
            self.assertEqual((r['alpha'], r['depth']), ('True', 'False'))
            self.assertEqual((int(r['pts']), int(r['duration']), int(r['libheif_index'])),
                             (80*i, 80, i))

    def test_leading_pictures_do_not_seek_forward_to_the_irap(self):
        for name in ('open', 'radl', 'false-sync', 'three-track'):
            g = self.groups[name]
            self.assertEqual([int(r['sample']) for r in g[5:9]], [7, 6, 8, 5])
            self.assertEqual([int(r['restart']) for r in g], [0]*8+[5]*4)
        for name in ('closed', 'radl', 'variable', 'false-sync'):
            self.assertEqual([r['planes_sha256'] for r in self.groups['open']],
                             [r['planes_sha256'] for r in self.groups[name]])
        self.assertEqual([int(x['duration']) for x in self.groups['variable']], [110, 90]*6)

    def test_clip_intersection_and_decode_limit_include_future_references(self):
        order = [0, 4, 2, 1, 3, 8, 6, 5, 7, 11, 10, 9]
        self.assertEqual(reorder.project(order, list(range(0, 1201, 100)),
                                         [(60, 100), (None, 20), (820, 40)]),
                         [(0, 0, 4, 0, 40), (1, 3, 4, 40, 60), (8, 5, 9, 120, 40)])
        for name in ('cuts', 'three-cuts'):
            last = self.groups[name][-1]
            self.assertEqual((int(last['sample']), int(last['input_end']), int(last['restart'])),
                             (5, 9, 5))
        for r in self.groups['three-track']+self.groups['three-cuts']:
            self.assertEqual((r['alpha'], r['depth']), ('True', 'True'))


if __name__ == '__main__':
    unittest.main()
