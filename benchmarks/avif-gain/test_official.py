# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline checks for the frozen public sample sets and result classes."""
from collections import Counter
import csv
import json
from pathlib import Path
import unittest
from subprocess import CompletedProcess
from unittest.mock import patch
from urllib.parse import urlparse

import numpy as np

import official
import public
import selection


class PublicSamples(unittest.TestCase):
    def test_inventory_matches_report(self):
        inventory = json.loads(official.MANIFEST.read_text())
        self.assertEqual({k: len(v['samples']) for k, v in inventory.items()},
                         {'av1-avif': 172, 'libavif': 79})
        paths = {}
        for repo, group in inventory.items():
            self.assertRegex(group['rev'], r'^[a-f0-9]{40}$')
            for path, sha in group['samples'].items():
                self.assertRegex(sha, r'^[a-f0-9]{64}$')
                self.assertTrue(path.endswith('.avif'))
                self.assertNotIn('..', Path(path).parts)
                self.assertFalse(Path(path).is_absolute())
                paths[repo, path] = sha
        self.assertEqual(len(set(paths.values())), 242)
        report = Path(__file__).resolve().parents[2]/'docs/avif-official.csv'
        with report.open(newline='') as f:
            rows = list(csv.DictReader(f))
        def cases(mode):
            pairs = [(r['repository'], r['path']) for r in rows if r['mode'] == mode]
            self.assertEqual(len(pairs), len(set(pairs)))
            return set(pairs)
        self.assertEqual(cases('primary'), set(paths))
        self.assertEqual(cases('map'), cases('display-hdr'))
        self.assertEqual(len(cases('map')), 15)
        self.assertTrue(cases('map') <= set(paths))
        self.assertEqual(len(rows), 281)

    def test_official_outcomes_and_previous_gaps(self):
        docs = official.REFERENCE.parent
        def read(name):
            with (docs/name).open(newline='') as f:
                return list(csv.DictReader(f))
        rows = read('avif-official.csv')
        results = {(r['repository'],r['path'],r['mode']):r for r in rows}
        for mode, matched in [('primary', 247), ('map', 11), ('display-hdr', 11)]:
            cases = [r for r in rows if r['mode'] == mode]
            expected = ({'same': matched, 'rejected-both': 3, 'only-rust': 1}
                        if mode == 'primary' else {'same': matched, 'rejected-both': 4})
            self.assertEqual(Counter(r['result'] for r in cases), expected)
            for r in cases:
                if r['result'] == 'only-rust':
                    self.assertEqual((r['repository'], r['path']), selection.QUEBEC)
                    self.assertEqual((r['original'], r['rust']), ('rejected', '360x182/8/3'))
                else:
                    self.assertEqual(r['original'], r['rust'])
                self.assertEqual(r['rust'] == 'rejected', r['result'] == 'rejected-both')
        self.assertEqual({(r['repository'], r['path']) for r in rows
                          if r['mode'] == 'primary' and r['result'] == 'rejected-both'},
                         {selection.APPLE, selection.CHIMERA, selection.GRID})
        self.assertEqual(results[(*selection.SHARED, 'primary')]['result'], 'same')
        gaps = read('avif-triage.csv')
        self.assertEqual(len({(r['repository'],r['path']) for r in gaps}), 71)
        self.assertEqual(len(gaps), 71)
        for case in gaps:
            row = results[case['repository'],case['path'],'primary']
            self.assertTrue(case['previous_error'] and case['resolution'])
            self.assertEqual((row['result'],row['rust']), ('same',case['layout']))
        alpha = read('avif-alpha.csv')
        self.assertEqual(len(alpha), 8)
        self.assertEqual(Counter(r['threads'] for r in alpha), {'1':4,'4':4})
        self.assertEqual(len({r['case'] for r in alpha}), 4)
        self.assertEqual(len({(r['case'],r['threads']) for r in alpha}), 8)
        for r in alpha:
            for mode in ['primary','map','display-hdr']:
                self.assertEqual(results['libavif','tests/data/'+r['case'],mode]['result'], 'same')
            self.assertEqual(int(r['alpha16_diff']), 0)
            self.assertLessEqual(int(r['formula16_max']), 1)
        official.check_regression(rows[::-1], rows)
        for broken in [rows[:-1], rows+[rows[0]], [dict(rows[0],rust='0x0/8/3')]+rows[1:]]:
            with self.assertRaises(ValueError):
                official.check_regression(broken, rows)

    def test_selected_yuv_is_separate_from_the_default_primary(self):
        with selection.REFERENCE.open(newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), 4)
        self.assertEqual({((r['repository'], r['path']), r['entry'], r['item'],
                           r['operating_point'], r['reference'], r['reference_frames'])
                          for r in rows}, {
            (selection.QUEBEC, 'primary', '1', '2', 'libavif', '1'),
            (selection.APPLE, 'point', '1', '1', 'libavif', '1'),
            (selection.APPLE, 'item', '2', '0', 'libheif', '1'),
            (selection.CHIMERA, 'item', '1', '0', 'libavif', '95'),
        })
        for r in rows:
            self.assertEqual((r['threads_1_4_equal'], r['sampling']), ('True', '420'))
            self.assertRegex(r['yuv_sha256'], r'^[0-9a-f]{64}$')
        self.assertEqual(selection.yuv(b'2 2 8 1 1\n' + bytes(6), (2, 2, 8), 1), bytes(6))
        for bad in (b'2 2 8 1 1\n', b'2 2 8 3 1\n' + bytes(6), b'2 2 8 1 95\n' + bytes(6)):
            with self.assertRaises(ValueError):
                selection.yuv(bad, (2, 2, 8), 1)

    def test_extra_primary_requires_native_pixels(self):
        with official.REFERENCE.open(newline='') as f:
            rows = list(csv.DictReader(f))
        with self.assertRaisesRegex(ValueError, 'inventory'):
            official.check_extra_primaries([], Path(), Path())
        # A successful exit and matching shape do not establish pixel equality.
        frame = CompletedProcess([], 0, b'360 182 8 1\n' + bytes(360*182*3//2), b'')
        with patch.object(official, 'invoke', return_value=frame):
            with self.assertRaisesRegex(ValueError, 'changed YUV'):
                official.check_extra_primaries(rows, Path(), Path())

    def test_timing_subset_and_seine_inputs(self):
        samples = json.loads(public.MANIFEST.read_text())
        self.assertEqual(len(samples), 18)
        self.assertEqual(len({s['case'] for s in samples}), 18)
        self.assertEqual(len({Path(urlparse(s['url']).path).name for s in samples}), 18)
        self.assertEqual({s['case'] for s in samples if s['measure']},
                         {'L1','L2','L3','L4','L5','C','K','Y','E06','E08'})
        source = json.loads(official.MANIFEST.read_text())['libavif']
        for entry in samples:
            self.assertRegex(entry['sha256'], r'^[a-f0-9]{64}$')
            self.assertEqual(urlparse(entry['url']).scheme, 'https')
            if entry['case'].startswith('L'):
                name = entry['url'].split('/' + source['rev'] + '/')[1]
                self.assertEqual(entry['sha256'], source['samples'][name])

    def test_both_rgba_policies_are_compared_against_libheif(self):
        with official.REFERENCE.open(newline='') as f:
            rows = list(csv.DictReader(f))
        depths = Counter()
        for row in rows:
            if row['mode']=='primary' and row['original'].endswith('/4'):
                self.assertEqual(row['compat_result'], 'same')
                self.assertEqual(row['compat_rust'], row['original'])
                depths[row['original'].split('/')[1], row['alpha_bits']] += 1
            else:
                for name in ('alpha_bits','compat_result','compat_rust'):
                    self.assertEqual(row[name], '')
        self.assertEqual(depths, {('8','8'):19, ('10','10'):9, ('12','12'):1})
        i = next(i for i, row in enumerate(rows) if row['alpha_bits'])
        for field in ('compat_result','compat_rust','alpha_bits'):
            changed = rows.copy()
            changed[i] = dict(rows[i], **{field: ''})
            with self.assertRaises(ValueError):
                official.check_regression(changed, rows)

    def test_compat_worker_must_report_coded_depth(self):
        for header in (b'1 1 8 4', b'1 1 8 4 9', b'1 1 8 4 12'):
            response = CompletedProcess([], 0, header+b'\n'+bytes(4), b'')
            with patch('official.subprocess.run', return_value=response) as cmd:
                if header.endswith(b' 12'):
                    result = official.read('mock', official.MANIFEST, 'primary', compat=True)
                    self.assertEqual((result[0], result[3]), ('1x1/8/4','12'))
                    self.assertEqual(cmd.call_args.args[0], ['mock','--libheif'])
                else:
                    with self.assertRaises(ValueError):
                        official.read('mock', official.MANIFEST, 'primary', compat=True)

    def test_wide_alpha_report(self):
        with official.REFERENCE.open(newline='') as f:
            cases = {(r['repository'],r['path']) for r in csv.DictReader(f)
                     if r['alpha_bits']=='8' and r['original'].endswith('/8/4')}
        with official.WIDE_REFERENCE.open(newline='') as f:
            wide = list(csv.DictReader(f))
        self.assertEqual(len(wide), 19)
        self.assertEqual({(r['repository'],r['path']) for r in wide}, cases)
        self.assertEqual(sum(int(r['pixels']) for r in wide), 9260592)
        self.assertEqual(sum(int(r['alpha_diff_pixels']) for r in wide), 11386)
        self.assertEqual(sum(int(r['alpha_diff_pixels'])>0 for r in wide), 8)
        for row in wide:
            for key in ('compat_equal','rgb_equal','formula_equal'):
                self.assertEqual(row[key], 'True')
            self.assertEqual(int(row['alpha_max_delta']), int(row['alpha_diff_pixels'])>0)

    def test_wide_alpha_rounding_does_not_mask_pixel_changes(self):
        src = np.zeros((1,256,4),dtype=np.uint8)
        src[0,:,3] = np.arange(256)
        original = src.astype(np.uint16)
        original *= 4
        original += src >> 6
        default = np.rint(src.astype(np.float64)*1023/255).astype(np.uint16)
        self.assertEqual(official.compare_wide_alpha(src, original, default, original),
                         (int(np.count_nonzero(original != default)), 1))
        for picture, channel in [(0,3),(1,3),(2,0),(2,3),(3,3)]:
            images = [src.copy(), original.copy(), default.copy(), original.copy()]
            images[picture][0,0,channel] += 1
            with self.assertRaises(ValueError):
                official.compare_wide_alpha(*images)

    def test_worker_problems_are_not_format_rejections(self):
        for code, error in [(-11, b''), (101, b'panic'), (127, b'loader failure'),
                            (1, b'missing dav1d decoder'), (1, b'expected libheif 1.23.7')]:
            failed = CompletedProcess([], code, b'', error)
            with patch('official.subprocess.run', return_value=failed):
                with self.assertRaises(ValueError):
                    official.read('mock', official.MANIFEST, 'primary')

    def test_rejections_never_count_as_equal_pixels(self):
        error = ('rejected', '', 'unsupported input')
        data = ('1x1/8/3', 'abc', '')
        self.assertEqual(official.classify(error, error), 'rejected-both')
        self.assertEqual(official.classify(data, error), 'only-original')
        self.assertEqual(official.classify(error, data), 'only-rust')
        self.assertEqual(official.classify(data, ('1x1/8/4','abc','')), 'different-layout')
        self.assertEqual(official.classify(data, (data[0],'def','')), 'different-pixels')
        self.assertEqual(official.classify(data, data), 'same')


if __name__ == '__main__':
    unittest.main()
