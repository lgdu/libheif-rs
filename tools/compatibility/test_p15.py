# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check P15 evidence using file identities and per-provider outputs."""
from collections import Counter
import csv
from itertools import product
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / 'docs/p15'


def read(path):
    with path.open(newline='') as stream:
        return list(csv.DictReader(stream))


class P15Results(unittest.TestCase):
    def test_optional_plugins_and_default_outcomes(self):
        cases = read(DOCS / 'cases.csv')
        self.assertEqual(Counter((r['mode'], r['base_original'], r['base_rust']) for r in cases), {
            ('default', 'pass', 'pass'): 278, ('modules', 'skip', 'skip'): 12,
            ('modules', 'pass', 'pass'): 9, ('modules', 'fail', 'fail'): 4})
        self.assertEqual(len({r['suite'] for r in cases if r['mode'] == 'modules'}), 10)
        self.assertEqual(sum(r['category'] == 'read' for r in cases), 47)
        self.assertEqual(sum(r['prior'] == 'fail' for r in cases), 98)
        self.assertTrue(all(r['original'] == r['rust'] == 'pass' for r in cases))

    def test_browser_stills(self):
        def key(row):
            return row['source'], row['path']
        manifest = read(ROOT / 'benchmarks/heic-public/samples.csv')
        panel = read(DOCS / 'web-public.csv')
        self.assertEqual(len(panel), 106)
        self.assertCountEqual(map(key, panel), map(key, manifest))
        playback = read(DOCS / 'web-playback.csv')
        self.assertCountEqual(map(key, playback), [key(r) for r in panel if r['status'] == 'demuxed'])
        self.assertEqual(Counter(r['outcome'] for r in playback), {'decoded': 40, 'decode': 8})
        self.assertEqual([r['frames'] for r in playback if r['oracle'] == 'n/a'], ['24'])
        pictures = {key(r) for r in panel if r['category'] == 'still'}
        active = {key(r) for r in panel if r['category'] != 'sequence'}
        self.assertEqual((len(pictures), len(active)), (101, 105))
        expected = set(product(('chromium', 'firefox'), active))
        for row in read(DOCS / 'web-software.csv'):
            expected.remove((row['browser'], key(row)))
            if key(row) in pictures:
                self.assertEqual((row['status'], row['result']), ('decoded', 'same'))
                self.assertEqual((row['changed_bytes'], row['max_error']), ('0', '0'))
                self.assertRegex(row['reference_sha256'], r'^[0-9a-f]{64}$')
                self.assertEqual(row['sha256'], row['reference_sha256'])
            else:
                self.assertEqual(row['result'], 'rejected')
                self.assertIn(row['status'], {'invalid', 'unsupported-container'})
        self.assertFalse(expected)

    def test_phone_pixels(self):
        expected = set(product(('1', '4'), (f'P{i:02}' for i in range(1, 16))))
        sizes = {}
        for r in read(DOCS / 'photos.csv'):
            expected.remove((r['cpus'], r['sample']))
            w, h, a, b = (int(r[k]) for k in ['width', 'height', 'map_width', 'map_height'])
            self.assertEqual((w, h), (2 * a, 2 * b))
            self.assertEqual(sizes.setdefault(r['sample'], (w, h)), (w, h))
            for k in ('rgb8_equal', 'map_y8_equal', 'headroom_f32_equal', 'linear_rgb16_equal', 'prior_checks_equal'):
                self.assertEqual(r[k], '1')
            self.assertEqual(r['different_pixels'], '0')
        self.assertFalse(expected)
        self.assertEqual(Counter(w * h for w, h in sizes.values()), {5712 * 4284: 12, 8064 * 6048: 3})

    def test_provider_masks_and_pixbuf(self):
        expected = {'0000', '1111', '0111', '1011', '1101', '1110'}
        for r in read(DOCS / 'providers.csv'):
            expected.remove(''.join(r[k] for k in ['LIBDE265', 'X265', 'DAV1D', 'AOM_ENCODER']))
            self.assertEqual((r['have'], r['descriptors'], r['get_encoder']), ('pass',) * 3)
        self.assertFalse(expected)
        results = read(DOCS / 'pixbuf.csv')
        self.assertEqual(len(results), 3)
        self.assertEqual(len({r['sample'] for r in results}), 3)
        for r in results:
            self.assertRegex(r['libheif_rgb_sha256'], r'^[0-9a-f]{64}$')
            self.assertEqual(r['rust_rgb_sha256'], r['libheif_rgb_sha256'])

    def test_conditional_fixtures(self):
        def cases(rows):
            self.assertEqual({r['result'] for r in rows}, {'ok'})
            keys = {(r['group'], r['crate'], r['harness'], r['test']) for r in rows}
            self.assertEqual(len(keys), len(rows))
            return keys
        x86 = cases(read(DOCS / 'conditional-x86_64.csv'))
        arm = cases(read(DOCS / 'conditional-aarch64.csv'))
        self.assertEqual(len(x86), 75)
        self.assertEqual(arm, {tuple(s.replace('avx2', 'neon') for s in k) for k in x86})
        previous = cases(read(ROOT / 'docs/p13-conditional.csv'))
        self.assertLess(previous, x86)
        self.assertEqual(Counter(k[0:3] for k in x86 - previous), {
            ('fixtures', 'heif', 'unittests src/lib.rs'): 8,
            ('fixtures', 'heif_core', 'unittests src/lib.rs'): 3})
