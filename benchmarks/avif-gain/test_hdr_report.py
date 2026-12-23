# SPDX-License-Identifier: LGPL-3.0-or-later
"""Offline integrity checks for the paired HDR measurements and native oracle."""
import csv
import unittest
from pathlib import Path

from stages import COMPONENTS
from transparent import CASES
from view_hdr import load

DOCS = Path(__file__).resolve().parents[2]/'docs'
ARCH = {'x86_64': (1, 4), 'aarch64': (1, 2)}
ALPHA = {case: name+'.avif' for case, name, _, _ in CASES}
PUBLIC = {'L1', 'L2', 'L3', 'L4', 'L5', 'K', 'C', 'Y', 'E06', 'E08'}


def read(name):
    with (DOCS/name).open(newline='') as f:
        return list(csv.DictReader(f))


class HdrReport(unittest.TestCase):
    def test_offline_report_links_each_profile_to_its_own_reference(self):
        report = load(DOCS)
        self.assertEqual(len(report['perf']), 68)
        self.assertEqual(len(report['stages']), 28)
        for row in report['stages']:
            self.assertEqual(row['threads'], 1)
            self.assertAlmostEqual(row['delta'], row['A_ms']/2-row['dav1d_ms'])

    def test_paired_budget_and_verdict(self):
        groups = {'public': PUBLIC, 'grid': {'S', 'P', 'T'}, 'transparent': set(ALPHA)}
        pending = {(arch, str(t), group, case) for arch, cpus in ARCH.items()
                   for t in cpus for group, cases in groups.items() for case in cases}
        for r in read('avif-hdr.csv'):
            pending.remove((r['arch'], r['threads'], r['group'], r['case']))
            self.assertEqual(r['op'], 'decode')
            self.assertEqual(r['q'], '90' if r['group']=='grid' else '')
            ms, rss = ([float(r[k+suffix]) for k in 'AD'] for suffix in ('_ms', '_mib'))
            self.assertGreater(min(*ms, *rss), 0)
            self.assertAlmostEqual(float(r['speed']), ms[0]/ms[1])
            self.assertAlmostEqual(float(r['saving']), 1-rss[1]/rss[0])
            speed, peak = ms[0] >= 2*ms[1], 10*rss[1] <= 7*rss[0]
            self.assertEqual((r['time_pass'], r['memory_pass'], r['both']),
                             (str(speed), str(peak), str(speed and peak)))
        self.assertFalse(pending)

    def test_diagnostics_are_separate_and_nonoverlapping(self):
        pending = {(arch, case) for arch in ARCH for case in PUBLIC | set(ALPHA)}
        for r in read('avif-hdr-stages.csv'):
            pending.remove((r['arch'], r['case']))
            self.assertEqual((r['rounds'], r['threads']), ('5', '1'))
            self.assertEqual(r['layout'], 'rgba' if r['case'] in ALPHA else 'rgb')
            wall = float(r['wall_ms'])
            self.assertAlmostEqual(sum(float(r[k+'_ms']) for k in COMPONENTS), wall)
            for k in COMPONENTS:
                self.assertAlmostEqual(float(r[k+'_pct']), 100*float(r[k+'_ms'])/wall)
        self.assertFalse(pending)

    def test_native_pq_output_and_straight_alpha(self):
        pending = {(arch, str(t), name) for arch, cpus in ARCH.items()
                   for t in cpus for name in ALPHA.values()}
        x86 = []
        for r in read('avif-hdr-compat.csv'):
            arch = r.pop('arch')
            pending.remove((arch, r['threads'], r['case']))
            self.assertEqual(int(r['compat_alpha16_diff']), 0)
            self.assertEqual(int(r['alpha16_diff']), 0)
            self.assertLessEqual(int(r['compat16_max']), 1)
            self.assertLessEqual(int(r['formula16_max']), 1)
            if arch == 'x86_64':
                x86.append(r)
        self.assertFalse(pending)
        self.assertEqual(x86, read('avif-alpha.csv'))


if __name__ == '__main__':
    unittest.main()
