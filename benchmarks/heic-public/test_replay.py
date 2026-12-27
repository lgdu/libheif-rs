# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import corpus
import replay


class PublicSamples(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_inventory_and_coverage(self):
        samples = corpus.manifest()
        self.assertEqual(set(r['source'] for r in samples), set(corpus.SOURCES))
        with replay.BASELINE.open(newline='') as stream:
            results = list(csv.DictReader(stream))
        expected = []
        for s in samples:
            key = s['source'], s['path'], s['category']
            expected.extend([key] * (2 if s['category'] == 'still' else 1))
        self.assertEqual(expected, [(r['source'], r['path'], r['category']) for r in results])
        self.assertEqual(sum(s['category'] == 'still' for s in samples), 101)
        controls = {'damaged': 'rejected-both', 'jpeg': 'rejected-both',
                    'avif': 'reference-only', 'sequence': 'same'}
        modes = {}
        for r in results:
            key = r['source'], r['path']
            modes.setdefault(key, []).append(r['mode'])
            if r['category'] == 'still':
                self.assertEqual((r['info'], r['result']), ('same', 'same'), key)
                bits = max(10, int(r['bits'])) if r['mode'].startswith('wide') else 8
                self.assertEqual(r['output_bits'], str(bits), key)
            else:
                self.assertEqual(r['result'], controls[r['category']], key)
            if r['result'] == 'same':
                self.assertEqual((r['changed'], r['max_error'], r['threads_1_4_equal']),
                                 ('0', '0', 'True'))
        for r in results:
            pair = ['rgba8', 'wide-alpha'] if r['alpha'] == '1' else ['rgb8', 'wide']
            self.assertEqual(modes[r['source'], r['path']],
                             pair if r['category'] == 'still' else ['rgb8'])

    def test_reject_duplicate_or_unexpected_paths(self):
        file = self.root/'manifest.csv'
        header = 'source,path,category,bytes,sha256\n'
        for path in ('../photo.heic', '/image.heic', 'a/./b', 'a//b', 'a\\b', 'double.heic'):
            line = f'heic.fyi,{path},still,1,{"a"*64}\n'
            file.write_text(header + line*(2 if path == 'double.heic' else 1))
            with self.assertRaises(ValueError):
                corpus.manifest(file)

    def test_offline_and_corrupted_cache(self):
        row = dict(source='heic-rs', path='a.heic', bytes='1', sha256=sha256(b'x').hexdigest())
        file = self.root/row['source']/row['path']
        with patch('pinned_input.subprocess.run', side_effect=AssertionError('unexpected network')):
            with self.assertRaisesRegex(ValueError, 'missing'):
                corpus.prepare([row], self.root, False)
            file.parent.mkdir()
            file.write_bytes(b'y')
            with self.assertRaisesRegex(ValueError, 'mismatch'):
                corpus.prepare([row], self.root, True)
            self.assertEqual(file.read_bytes(), b'y')
            file.write_bytes(b'x')
            self.assertEqual(corpus.prepare([row], self.root, False), [(row, file)])

    def test_changed_samples_count_words(self):
        a, b = self.root/'a', self.root/'b'
        a.write_bytes(b'head\xff\x00\x00\x01')
        b.write_bytes(b'head\x00\x01\x00\x01')
        self.assertEqual(replay.delta(a, b, True, 4), (1, 1))
        with self.assertRaisesRegex(ValueError, 'length mismatch'):
            b.write_bytes(b'head')
            replay.delta(a, b, True, 4)

    def test_worker_errors_are_not_image_rejections(self):
        for code in (2, -11, 127):
            with patch('replay.subprocess.run') as run:
                run.return_value.returncode = code
                with self.assertRaisesRegex(ValueError, 'failed'):
                    replay.invoke('rust', Path('test.heic'), 1, 'info')

    def test_thread_mismatch_and_wrong_geometry_abort(self):
        for bad in (b'1 1 8\n123', b'1 1 8\n12', b'3 1 8\n123456789'):
            frames = iter([b'1 1 8\nabc', bad])

            def fake(*args):
                args[-1].write(next(frames))
                return True, ''

            with patch('replay.invoke', fake), self.assertRaises(ValueError):
                replay.raster('rust', Path('test.heic'), 'rgb8', (1, 1), self.root)

    def test_changed_result_fails_check(self):
        report = self.root/'baseline.csv'
        report.write_text('source,path,mode,result\nlibheif,a,rgb8,same\n')
        with self.assertRaisesRegex(ValueError, 'baseline changed'):
            replay.check([dict(source='libheif', path='a', mode='rgb8', result='reference-only')],
                         'libheif', report)
        with self.assertRaisesRegex(ValueError, 'expected 1'):
            replay.check([], 'libheif', report)


if __name__ == '__main__':
    unittest.main()
