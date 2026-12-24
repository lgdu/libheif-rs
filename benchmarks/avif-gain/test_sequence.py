# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline checks for the track report and the workers' framed byte stream."""
from collections import Counter
import csv
import json
import unittest

import official
import selection
import sequence as seq


class Sequences(unittest.TestCase):
    def test_timelines_and_still_control(self):
        with seq.FRAMES.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 100)
        for group, clip in ((rows[:95], seq.CHIMERA), (rows[95:], seq.COLOR)):
            for i, row in enumerate(group):
                self.assertEqual(row['clip'], clip.name)
                keys = 'index pts duration timescale sync width height bits sampling'.split()
                self.assertEqual(tuple(int(row[k]) for k in keys),
                                 (i, sum(clip.durations[:i]), clip.durations[i], clip.scale, int(i == 0),
                                  clip.width, clip.height, clip.depth, 420))
                self.assertGreater(int(row['sample_bytes']), 0)
                for key in ['sample_sha256', 'yuv_sha256']:
                    self.assertRegex(row[key], r'^[0-9a-f]{64}$')
        with selection.REFERENCE.open(newline='') as f:
            still = next(r for r in csv.DictReader(f) if r['path'] == seq.ANDROID[1])
        self.assertEqual(still['yuv_sha256'], rows[0]['yuv_sha256'])
        self.assertEqual(int(rows[94]['pts']) + int(rows[94]['duration']), 95095)
        self.assertGreater(len({r['yuv_sha256'] for r in rows[:95]}), 1)

    def test_coverage_is_by_path_and_excludes_partial_playback(self):
        manifest = json.loads(official.MANIFEST.read_text())
        with seq.TRACKS.open(newline='') as f:
            rows = list(csv.DictReader(f))
        by_path = {(r['repository'], r['path']): r for r in rows}
        self.assertEqual(len(by_path), 11)
        for repo, name in by_path:
            self.assertIn(name, manifest[repo]['samples'])
        self.assertEqual(Counter(r['result'] for r in rows),
                         {'same': 3, 'multiple-tracks': 7, 'split-picture': 1})
        for key, expected in [(seq.NETFLIX, ('95', '95', '95')),
                              (seq.ANDROID, ('95', 'no-pitm', '95')),
                              (seq.COLORS, ('5', '5', '5')), (seq.SPLIT, ('1', '2', '2'))]:
            self.assertEqual(tuple(by_path[key][k] for k in
                                   ['rust_frames', 'libheif_frames', 'libavif_frames']), expected)

    def test_bad_timing_missing_and_extra_pixels_fail(self):
        clip = seq.Clip('tiny', 1, 2, 2, 8, 30, 1, 30, (1,))
        head = b'1 2 2 30 1 30\n'
        sample = b'0 1 2 2 8 1\n' + bytes(6)
        self.assertEqual(list(seq.frames(head + sample, clip)), [bytes(6)])
        for bad in [sample[:-1], sample + sample, sample.replace(b'0 1', b'1 1'),
                    sample.replace(b'0 1', b'0 2'), b'']:
            with self.assertRaises(ValueError):
                list(seq.frames(head + bad, clip))
        raw = head + b'1 1 4\nabcd0 1 1 2\nxy'
        reference = head + b'1 2\nxy'
        self.assertEqual(len(list(seq.packets(raw, reference, clip))), 1)
        with self.assertRaises(ValueError):
            list(seq.packets(raw, reference[:-1]+b'z', clip))
