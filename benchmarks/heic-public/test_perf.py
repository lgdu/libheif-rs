# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check the published summaries without any native libraries or photos."""
from collections import Counter
import unittest
from xml.etree import ElementTree

from perf import ORDER, SDK_SHA256, SDK_VERSION
from perf_report import FIELDS, STACKS, highlights, ratios, reduce_profile, reduce_run, rendered, targets


class Performance(unittest.TestCase):
    def test_every_stack_runs_in_each_slot_equally(self):
        self.assertEqual(len(set(ORDER)), 6)
        for slots in zip(*ORDER):
            self.assertEqual(Counter(slots), {k:2 for k in STACKS})

    def test_reduce_uses_median_time_and_largest_process_peak(self):
        trials = [(i, 11+i) for i in range(1, 13)]
        report = dict(runs=12, warmups=2, arch='aarch64', sdk=SDK_VERSION,
                      links={'rust': {'decoder': SDK_SHA256['aarch64']}},
                      rows=[dict(label='file', cpus=1, width=64, height=64, grid=0,
                                 trials_ns_kib={k:trials for k in STACKS})])
        row, = reduce_run(report)
        self.assertEqual(len(row), len(FIELDS))
        self.assertEqual(row[6], SDK_VERSION)
        self.assertEqual(row[7:], [6.5, 23]*3)
        trials.pop()
        with self.assertRaises(ValueError):
            list(reduce_run(report))

    def test_reject_mismatched_sdk_before_reporting(self):
        for version, arch in [('v0.1.0', 'x86_64'), (SDK_VERSION, 'aarch64')]:
            report = dict(runs=12, warmups=2, arch='x86_64', rows=[], sdk=version,
                          links={'rust': {'decoder': SDK_SHA256[arch]}})
            with self.assertRaisesRegex(ValueError, 'official libde265-rs'):
                list(reduce_run(report))

    def test_headline_slowdown_uses_time_ratio(self):
        rows = [dict(arch=arch, cpus='2', upstream_median_ns=100, rust_median_ns=125,
                     upstream_peak_kib=100, rust_peak_kib=70) for arch in SDK_SHA256]
        en, zh = highlights(rows)
        self.assertIn('25.0% longer to decode, 30.0% lower peak RSS', en)
        self.assertIn('耗时增加 25.0%，峰值 RSS 下降 30.0%', zh)

    def test_profile_subtracts_inside_each_serial_trial(self):
        trials = [(10, 9), (50, 1), (60, 50)]*4
        pair = dict(label='sample', total_codec_ns=dict(before=trials, after=trials))
        digest = SDK_SHA256['x86_64']
        report = dict(arch='x86_64', cpus=[0, 2], sdk=SDK_VERSION, runs=12, warmups=2,
                      rows=[dict(label='sample', cpus=1), dict(label='sample', cpus=2)],
                      links={'rust': {'decoder': digest}}, profile=dict(cpu=0, decoder=digest, rows=[pair]))
        row, = reduce_profile(report)
        self.assertEqual(row[2:], [50, 9, 10]*2)
        with self.assertRaisesRegex(ValueError, 'profile environment'):
            list(reduce_profile(dict(report, arch='aarch64')))
        with self.assertRaisesRegex(ValueError, 'profile environment'):
            list(reduce_profile(dict(report, cpus=[2, 0])))
        with self.assertRaisesRegex(ValueError, 'profile environment'):
            list(reduce_profile(dict(report, profile=dict(report['profile'], decoder=SDK_SHA256['aarch64']))))
        with self.assertRaisesRegex(ValueError, 'different profile input'):
            list(reduce_profile(dict(report, rows=[dict(label='other', cpus=1)])))
        trials[-1] = (10, 11)
        with self.assertRaisesRegex(ValueError, 'invalid profile trial'):
            list(reduce_profile(report))

    def test_targets_require_both_on_the_same_file_before_rounding(self):
        rows = [dict(arch='aarch64', cpus='1', upstream_median_ns=10000, upstream_peak_kib=10000,
                     rust_median_ns=t, rust_peak_kib=m, same_codec_median_ns=10000, same_codec_peak_kib=10000)
                for t, m in [(5000, 7000), (5001, 7000), (5000, 7001)]]
        self.assertIn('| ARM64 | 1 | Rust codec | 3 | 2 | 2 | 1 |', targets(rows))

    def test_ratios_are_geometric_and_signed(self):
        def case(ns, kib):
            return dict(upstream_median_ns=100, upstream_peak_kib=100,
                        rust_median_ns=ns, rust_peak_kib=kib)

        self.assertEqual(ratios([case(100, 25), case(25, 100)], 'rust'), ('2.00×', '−50.0%'))
        self.assertEqual(ratios([case(200, 125)], 'rust'), ('0.50×', '+25.0%'))

    def test_readme_and_charts_match_the_measured_summary(self):
        for path, expected in rendered():
            self.assertEqual(path.read_text(encoding='utf-8'), expected, path.name)
            if path.suffix == '.svg':
                ElementTree.fromstring(expected)


if __name__ == '__main__':
    unittest.main()
