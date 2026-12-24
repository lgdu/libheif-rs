# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline checks for the track report and the workers' framed byte stream."""
from collections import Counter, defaultdict
import csv
import json
import unittest

import official
import selection
import sequence as seq


class Sequences(unittest.TestCase):
    def test_timelines_and_still_control(self):
        by_path = defaultdict(list)
        with seq.FRAMES.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 314)
        self.assertEqual(Counter(r['alpha_range'] for r in rows),
                         {'limited': 97, 'full': 10, '': 207})
        self.assertEqual(sum(r['alpha_sha256'] != r['expanded_alpha_sha256'] for r in rows), 91)
        for row in rows:
            by_path[row['repository'], row['path']].append(row)
        self.assertEqual(by_path.keys(), seq.CLIPS.keys())
        for case, clip in seq.CLIPS.items():
            group = by_path[case]
            self.assertEqual(len(group), 1 if clip.hidden_alpha else clip.count)
            for i, row in enumerate(group):
                self.assertEqual(row['clip'], clip.name)
                keys = 'index pts duration timescale sync width height bits sampling'.split()
                self.assertEqual(tuple(int(row[k]) for k in keys),
                                 (i, sum(clip.durations[:i]), clip.durations[i], clip.scale,
                                  int(i in clip.sync), clip.width, clip.height, clip.depth,
                                  (400, 420, 422, 444)[clip.chroma]))
                self.assertGreater(int(row['sample_bytes']), 0)
                for key, present in [('sample_sha256', True), ('yuv_sha256', True),
                                     ('depth_sha256', clip.depth_map), ('alpha_sha256', clip.alpha),
                                     ('expanded_alpha_sha256', clip.alpha)]:
                    if present:
                        self.assertRegex(row[key], r'^[0-9a-f]{64}$')
                    else:
                        self.assertEqual(row[key], '')
        with selection.REFERENCE.open(newline='') as f:
            still = next(r for r in csv.DictReader(f) if r['path'] == seq.ANDROID[1])
        chimera = by_path[seq.NETFLIX]
        self.assertEqual(still['yuv_sha256'], chimera[0]['yuv_sha256'])
        self.assertEqual(int(chimera[94]['pts']) + int(chimera[94]['duration']), 95095)
        self.assertEqual(len({r['yuv_sha256'] for r in chimera}), 95)
        for key in ('sample_sha256', 'yuv_sha256'):
            self.assertEqual([r[key] for r in chimera], [r[key] for r in by_path[seq.ANDROID]])

    def test_coverage_is_by_path_and_excludes_partial_playback(self):
        manifest = json.loads(official.MANIFEST.read_text())
        with seq.TRACKS.open(newline='') as f:
            rows = list(csv.DictReader(f))
        by_path = {(r['repository'], r['path']): r for r in rows}
        self.assertEqual(len(rows), 11)
        self.assertEqual(by_path.keys(), seq.CLIPS.keys())
        self.assertEqual(Counter(r['result'] for r in rows), {'same': 10, 'missing-alpha': 1})
        for case, clip in seq.CLIPS.items():
            self.assertIn(case[1], manifest[case[0]]['samples'])
            row = by_path[case]
            count = str(1 if clip.hidden_alpha else clip.count)
            self.assertEqual((row['rust_frames'], row['libheif_frames'], row['libavif_frames']),
                             (count, 'no-pitm' if case == seq.ANDROID else count, count))
            self.assertEqual(row['samples'], str(clip.count))
            self.assertEqual(row['plays'], 'infinite' if clip.repeat else '1')
            self.assertEqual(row['passes_checked'], '2' if clip.repeat and not clip.hidden_alpha else '1')
            self.assertEqual(row['auxiliary'], 'alpha' if clip.alpha else 'depth' if clip.depth_map else '')
            self.assertEqual(row['audio'], str(int(clip.audio)))

    def test_bad_timing_missing_and_extra_pixels_fail(self):
        clip = seq.Clip('tiny', 1, 2, 2, 8, 30, 1, 30, (1,))
        head = b'1 2 2 30 1 30\n'
        frame_header = head + b'1 0 0 0 1\n'
        sample = b'0 1 2 2 8 1 0 0 0\n' + bytes(6)
        self.assertEqual(next(seq.frames(frame_header + sample, clip, 'rust')).yuv, bytes(6))
        for bad in [sample[:-1], sample + sample, sample.replace(b'0 1', b'1 1'),
                    sample.replace(b'0 1', b'0 2'), sample.replace(b'1 0 0 0', b'1 8 0 0'), b'']:
            with self.assertRaises(ValueError):
                list(seq.frames(frame_header + bad, clip, 'rust'))
        raw = head + b'1 1 4\nabcd0 1 1 2\nxy'
        reference = head + b'1 2\nxy'
        self.assertEqual(len(list(seq.packets(raw, reference, clip))), 1)
        with self.assertRaises(ValueError):
            list(seq.packets(raw, reference[:-1]+b'z', clip))
