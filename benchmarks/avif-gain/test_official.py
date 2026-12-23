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

import official
import public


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
            self.assertEqual(Counter(r['result'] for r in cases),
                             {'same':matched, 'rejected-both':4})
            for r in cases:
                self.assertEqual(r['original'], r['rust'])
                self.assertEqual(r['rust'] == 'rejected', r['result'] == 'rejected-both')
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
