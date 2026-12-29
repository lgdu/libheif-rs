# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from p175_report import ARCHES, P18, ROUNDS, SPLIT_ROUNDS, checksum, latency, read, workloads


class SequenceTimings(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.current = 'f' * 40
        self.files = [self.root / arch / 'latency.csv' for arch in ARCHES]
        for path in self.files:
            path.parent.mkdir()
            self.generate(path, workloads(True), ROUNDS)
            self.generate(path.with_name('split.csv'), [(21312, 'index'), (21312, 'lookup')], SPLIT_ROUNDS)

    def generate(self, path, cases, rounds):
        with path.open('w', newline='') as f:
            writer = csv.writer(f)
            writer.writerow('arch version commit frames mode trial order ns peak_kib digest'.split())
            for i in range(1, rounds + 1):
                for version, commit in [('before', P18), ('after', self.current)]:
                    for n, mode in cases:
                        # The long index trials have short lookups and vice versa.
                        ns = (rounds + 1 - i) if mode == 'lookup' else i
                        writer.writerow([path.parent.name, version, commit, n, mode, i,
                                         (i + (version == 'before')) % 2, ns, i, checksum(n, mode)])

    def test_paired_totals_and_nearest_rank(self):
        latency(self.files, self.root, self.current, p19=True)
        self.assertEqual(len(read(self.root / 'latency-trials.csv')), 1296)
        self.assertEqual(len(read(self.root / 'split-trials.csv')), 800)
        split = read(self.root / 'split.csv')
        self.assertEqual(len(split), 6)
        for row in split:
            self.assertEqual(row['p18_p95_ns'], '101' if row['mode'] == 'total' else '95')
            self.assertEqual(row['p19_peak_kib'], '100')

    def test_inconsistent_observations(self):
        path = self.files[0].with_name('split.csv')
        rows = read(path)
        for key, change in [('peak_kib', '8'), ('order', '1'), ('digest', '0'), ('commit', self.current),
                            ('trial', '2'), ('version', 'other')]:
            with self.subTest(key=key):
                with path.open('w', newline='') as f:
                    writer = csv.DictWriter(f, rows[0].keys())
                    writer.writeheader()
                    writer.writerows([dict(rows[0], **{key: change}), *rows[1:]])
                with self.assertRaises(ValueError):
                    latency(self.files, self.root, self.current, p19=True)
