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

    def test_seeks_cover_every_sample_and_loop_boundary(self):
        groups = defaultdict(list)
        with seq.SEEKS.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 330)
        self.assertEqual(sum(int(r['timestamp_checks']) for r in rows), 636)
        self.assertEqual(Counter(r['libavif_nth'] for r in rows if r['play'] == '0'),
                         {'same': 313, 'decode-color-failed': 1, 'missing-alpha': 1})
        self.assertEqual(Counter(r['rust'] for r in rows),
                         {'same': 328, 'fallback': 1, 'missing-alpha': 1})
        for r in rows:
            groups[r['repository'], r['path']].append(r)
        self.assertEqual(groups.keys(), seq.CLIPS.keys())
        for case, clip in seq.CLIPS.items():
            group = groups[case]
            passes = 2 if clip.repeat and not clip.hidden_alpha else 1
            self.assertEqual(len(group), passes * clip.count)
            pts = 0
            for n, r in enumerate(group):
                play, i = divmod(n, clip.count)
                delta = clip.durations[i]
                self.assertEqual(tuple(int(r[k]) for k in ('number','play','index','pts','duration',
                                                           'timescale','timestamp_checks')),
                                 (n, play, i, pts, delta, clip.scale, 1 + (delta != 1)))
                pts += delta
                common = max(s for s in clip.sync if s <= i)
                self.assertEqual(int(r['common_sync']), common)
                self.assertEqual(int(r['color_sync']), common)
                self.assertEqual(r['alpha_sync'], str(4 if i == 4 and clip == seq.TWELVE else common)
                                 if clip.alpha else '')
                self.assertEqual(r['depth_sync'], '0' if clip.depth_map else '')
                result = r['rust'], r['libavif_nth'], r['restart']
                if case == seq.SPLIT and i == 1:
                    self.assertEqual(result, ('fallback', 'decode-color-failed', '0'))
                elif clip.hidden_alpha and i == 1:
                    self.assertEqual(result, ('missing-alpha', 'missing-alpha', ''))
                else:
                    self.assertEqual(result, ('same', 'same', str(common)))

    def test_seeking_rejects_shifted_timestamps_sync_errors_and_corrupt_planes(self):
        clip = seq.Clip('tiny', 1, 2, 2, 8, 30, 2, 30, (2,))
        frame = seq.Frame(bytes(6), b'', b'', b'', False)
        nth = b'0 0 30 0 2 0\n2 2 8 1 0 0\n' + frame.yuv
        rust = b'0 0 2 0 -1 -1 0 0 2\n2 2 8 1 0 0 0\n' + frame.yuv
        statuses = seq.seek.nth(nth, clip, [frame])
        self.assertEqual(statuses, ['same'])
        output = seq.seek.verify(rust, clip, [frame], 1, statuses)
        self.assertEqual(output[0]['timestamp_checks'], 2)
        for bad in [nth[:-1], nth+b'a', nth.replace(b'30 0', b'30 1'), nth.replace(b'2 0\n', b'2 1\n')]:
            with self.assertRaises(ValueError):
                seq.seek.nth(bad, clip, [frame])
        for bad in [rust[:-1]+b'x', rust+b'x', rust.replace(b'0 0 2\n', b'0 1 2\n'),
                    rust.replace(b'0 0 2\n', b'0 0 1\n'), rust.replace(b'2 2 8', b'2 4 8')]:
            with self.assertRaises(ValueError):
                seq.seek.verify(bad, clip, [frame], 1, statuses)

    def test_delayed_replays_check_output_count_and_actual_latency(self):
        with seq.DELAY.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), len(seq.CLIPS))
        self.assertEqual({(r['repository'], r['path']) for r in rows}, set(seq.CLIPS))
        self.assertEqual(sum(int(r['frames']) for r in rows), 329)
        for row in rows:
            clip = seq.CLIPS[row['repository'], row['path']]
            passes = 2 if clip.repeat and not clip.hidden_alpha else 1
            self.assertEqual(int(row['passes']), passes)
            self.assertEqual(int(row['frames']), 1 if clip.hidden_alpha else clip.count*passes)
            self.assertEqual(row['result'], 'missing-alpha' if clip.hidden_alpha else 'same')
            self.assertIn(int(row['max_pending']), range(1, 5))

    def test_edited_timeline_is_independent_of_media_order(self):
        cases = {c.name:c for c in [*seq.CLIPS.values(), seq.VFR]}
        with seq.EDITS.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 9)
        self.assertEqual(sum(int(r['frames']) for r in rows), 47)
        self.assertEqual(sum(int(r['seeks_per_mode']) for r in rows), 133)
        self.assertEqual(seq.playback.project(seq.VFR, [(620, 5)]),
                         (620, [(0, 0, 95), (1, 95, 250), (2, 345, 275)]))
        with self.assertRaises(ValueError):
            seq.playback.project(seq.CHIMERA, [(1, 95090)])
        with self.assertRaises(ValueError):
            seq.playback.project(seq.ALPHA, [(1, 0)])
        for r in rows:
            clip = cases[r['clip']]
            entries = [tuple(map(int, e.split('@'))) for e in r['edits'].split()]
            ticks, spans = seq.playback.project(clip, entries)
            plays = int(r['plays'])
            self.assertEqual((r['case'], int(r['version']), plays, entries),
                             next(c for c in seq.playback.CASES[clip.name] if c[0] == r['case']))
            self.assertEqual((ticks, clip.scale, len(spans)*plays),
                             (int(r['ticks']), int(r['timescale']), int(r['frames'])))
            self.assertEqual(spans, list(zip(*(map(int, r[k].split())
                                              for k in ('samples', 'pts', 'durations')), strict=True)))
            self.assertEqual(sum(2 + (d > 1) for _, _, d in spans)*plays, int(r['seeks_per_mode']))
            self.assertEqual((r['rust'], r['libheif'], r['libavif']),
                             ('same', 'physical', 'reject' if plays > 1 else 'physical'))

    def test_trace_rejects_a_stale_source_or_undrained_last_frame(self):
        clip = seq.Clip('tiny', 1, 2, 2, 8, 30, 2, 30, (2,))
        frame = seq.Frame(bytes(6), b'', b'', b'', False)
        head = b'1 2 2 30 2 30\n1 0 0 0 2\n1 2\n'
        body = b'0 2 2 2 8 1 0 0 0\n' + frame.yuv

        def verify(payload):
            return seq.playback.trace(head+payload, clip, [frame], (2, [(0, 0, 2)]), 1, 1, 4)
        self.assertEqual(verify(b'0 0\n'+body), 0)
        for bad in (b'0 1\n'+body, b'1 0\n'+body, b'0 0\n'+body[:-1], b'0 0\n'+body+b'x'):
            with self.assertRaises(ValueError):
                verify(bad)
