# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from collections import Counter
import unittest

import seek
import seek_aux
import sequence


def read(path):
    with path.open(encoding='utf-8', newline='') as f:
        return list(csv.DictReader(f))


class SeekEvidence(unittest.TestCase):
    def test_public_order_clocks_pixels_and_actual_starts(self):
        rows = read(seek.BASELINE)
        inputs = seek.inventory()
        self.assertEqual((len(inputs), len(rows)), (8, 550))
        self.assertEqual(sum(r['start'] != '0' for r in rows), 298)
        self.assertEqual(sum(int(r['fallback']) for r in rows), 14)
        self.assertEqual(sum(len(seek.indices(x, 'restart')) > 1 for x in inputs), 4)
        self.assertEqual(sum(x['thumbnail'] != '0' for x in inputs), 3)
        self.assertEqual(Counter(x['path'] for x in rows),
                         {s['path']: int(s['frames']) for s in inputs})
        for sample in inputs:
            group = [x for x in rows if x['path'] == sample['path']]
            pts = 0
            for i, row in enumerate(group):
                self.assertEqual((row['source'], int(row['index']), int(row['pts'])),
                                 (sample['source'], i, pts))
                self.assertGreater(int(row['duration']), 0)
                pts += int(row['duration'])
                sync = seek.indices(sample, 'sync')
                self.assertEqual(int(row['sync']), int(i in sync))
                self.assertEqual(int(row['declared']), max(x for x in sync if x <= i))
                self.assertEqual(int(row['start']),
                                 max(x for x in seek.indices(sample, 'restart') if x <= i))
                self.assertEqual(int(row['fallback']), int(row['start'] != row['declared']))
                self.assertEqual(row['successor'], str(i+1) if i+1 < len(group) else 'eof')
                self.assertEqual(row['threads_1_4_equal'], 'True')
                self.assertRegex(row['yuv_sha256'], '^[0-9a-f]{64}$')
                for key in ('frame_seek', 'pts_first', 'pts_last', 'ffmpeg_seek'):
                    self.assertEqual(row[key], 'same')
        original = read(sequence.BASELINE)
        self.assertEqual([r['yuv_sha256'] for r in rows if r['source'] == 'heic.fyi'],
                         [r['yuv_sha256'] for r in original])

    def test_mismatched_restart_or_tick_is_fatal(self):
        frame = dict(pts=320, duration=40)
        good = [8, 320, 40, 8, 6, 6, 6]
        seek.check_seek(good, frame, 8, 6)
        for idx in range(1, len(good)):
            bad = good.copy()
            bad[idx] += 1
            with self.assertRaises(ValueError):
                seek.check_seek(bad, frame, 8, 6)

    def test_only_sync_tables_differ_between_auxiliary_cases(self):
        rows = read(seek_aux.BASELINE)
        self.assertEqual(Counter(r['case'] for r in rows),
                         {'aligned': 12, 'false-sync': 12, 'missing-sync': 12})
        for i in range(12):
            group = [r for r in rows if int(r['index']) == i]
            self.assertEqual(len(group), 3)
            for field in ('color_sha256', 'alpha_sha256', 'depth_sha256'):
                self.assertEqual(len({r[field] for r in group}), 1)
            for r in group:
                self.assertEqual((int(r['pts']), int(r['duration']), int(r['timescale'])),
                                 (100*i, 100, 1200))
                start = 6 if i >= 6 and r['case'] != 'missing-sync' else 0
                self.assertEqual(int(r['start']), start)
                self.assertEqual(int(r['declared']), 9 if r['case'] == 'false-sync' and i >= 9 else start)
                self.assertEqual(r['threads_1_4_equal'], 'True')


if __name__ == '__main__':
    unittest.main()
