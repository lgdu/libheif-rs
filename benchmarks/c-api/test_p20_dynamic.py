# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p20_dynamic import TRIALS, account, occupancy, summarize


class DynamicClient(unittest.TestCase):
    def test_mapping_ownership_and_spaces(self):
        names = ["", "[heap]", "[stack]", "/tmp/moved lib/libheif.so.1",
                 "/lib/libde265.so.0", "/lib/libdav1d.so.7", "/lib/libx265.so.215",
                 "/lib/libaom.so.3", "/lib/libstdc++.so.6", "[vdso]"]
        maps = "".join(f"0000-1000 r--p 00000000 00:00 0 {name}\n"
                       "Size: 2048 kB\nRss: 4 kB\nAnonymous: 0 kB\n" for name in names)
        self.assertEqual(occupancy(maps), dict(total_kib=40, anonymous_kib=12, heif_kib=4,
                                               decoders_kib=8, encoders_kib=8, other_kib=8))
        with self.assertRaises(ValueError):
            occupancy("Rss: 4 kB\n")

    def test_clocks_and_overlap(self):
        base = dict(wall_ns=500, process_ns=720, native_api_cpu_ns=350, child_ns=100,
                    native_sum_ns=300, native_union_ns=300, caller_ns=130, children=2,
                    calls=48, contexts=2)
        hevc = dict(base, requested=2, packets=4, planes=6)
        av1 = dict(base, child_ns=0, children=0, pools=0, max_threads=1, callbacks=1)
        self.assertEqual(account(hevc, "HEIC", 1), dict(clock="wall", self_ns=200))
        self.assertEqual(account(hevc, "HEIC", 2), dict(clock="process", self_ns=270))
        self.assertEqual(account(av1, "AVIF", 2), dict(clock="process", self_ns=370))
        self.assertEqual(account(dict(av1, contexts=1, pools=1, children=2, child_ns=5,
                                      max_threads=2), "AVIF", 2), dict(clock="wall", self_ns=200))
        for patch in ({"child_ns": 0}, {"native_union_ns": 290}, {"children": 1}, {"planes": 4}):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                account(dict(hevc, **patch), "HEIC", 1)

    def test_peak_uses_only_uninstrumented_score(self):
        row = dict(original_median_ns=1000, rust_median_ns=1300, original_peak_kib=100, rust_peak_kib=70)
        trials = [dict(trial=i+1, engine=e, self_ns=elapsed, contexts=1, clock="wall")
                  for i in range(TRIALS) for e, elapsed in (("original", 200), ("rust", 100))]
        result = summarize(row, trials)
        self.assertEqual((result["self_ok"], result["memory_ok"], result["both_ok"]), (1, 1, 1))
        self.assertLess(float(result["overall_speedup"]), 1)
        self.assertEqual(summarize(dict(row, rust_peak_kib=71), trials)["both_ok"], 0)
        with self.assertRaises(ValueError):
            summarize(row, trials[:-1])
