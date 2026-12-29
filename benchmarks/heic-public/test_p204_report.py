# SPDX-License-Identifier: LGPL-3.0-or-later
"""Recompute every published AVIF score from individual worker measurements."""
import csv
from itertools import product
from statistics import median
import unittest

from p204_report import (FIXTURES, KEY, METER, PREVIOUS, ROOT, RUNNERS, TRIALS,
                         WORKERS, goals, own_time, reference)


def read(name):
    with (ROOT / f"docs/p20/perf/{name}.csv").open() as f:
        return list(csv.DictReader(f))


def key(row):
    return tuple(row[k] for k in KEY.split())


class AvifAttribution(unittest.TestCase):
    def test_serial_and_concurrent_clocks(self):
        sample = dict(wall_ns=100, process_ns=174, caller_ns=84, dav1d_sum_ns=65,
                      dav1d_union_ns=65, dav1d_cpu_ns=60, calls=32, callbacks=2,
                      contexts=1, codec_threads=2)
        self.assertEqual(own_time(sample, False, 2), (35, 24, 35))
        grid = dict(sample, contexts=4, codec_threads=1, dav1d_sum_ns=122, dav1d_cpu_ns=119)
        self.assertEqual(own_time(grid, True, 2), (35, 55, 55))
        with self.assertRaisesRegex(ValueError, "overlap"):
            own_time(grid, True, 1)
        for change in (dict(contexts=3), dict(codec_threads=2), dict(dav1d_cpu_ns=174),
                       dict(dav1d_union_ns=100), dict(dav1d_sum_ns=64), dict(calls=9)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                own_time({**grid, **change}, True, 2)

    def test_exact_thresholds(self):
        self.assertEqual(goals(100, 50, 100, 70), (True, True))
        self.assertEqual(goals(99.5, 50, 100, 70), (False, True))
        self.assertEqual(goals(100, 50, 100, 71), (True, False))
        with self.assertRaises(ValueError):
            goals(100, 0, 100, 70)

    def test_public_record(self):
        builds, scores, calls, runs = map(read, ("builds", "decode", "self-trials", "trials"))
        self.assertEqual([(b["runner"], b["arch"]) for b in builds], list(RUNNERS))
        self.assertEqual(len({b["revision"] for b in builds}), 1)
        self.assertEqual({b["previous"] for b in builds}, {PREVIOUS})
        self.assertEqual(builds[1]["dav1d"], builds[2]["dav1d"])
        self.assertNotEqual(builds[0]["dav1d"], builds[1]["dav1d"])
        self.assertEqual([key(r) for r in scores],
                         [(*m, f, c) for m, f, c in product(RUNNERS, FIXTURES, ("1", "2"))])
        self.assertEqual(len(runs), TRIALS * len(scores))
        self.assertEqual(len(calls), TRIALS * len(scores) * 2)
        control = reference()
        self.assertTrue(any(float(r["overall_speedup"]) < 2 and r["both_ok"] == "1" for r in scores))
        for row in scores:
            with self.subTest(case=key(row)):
                _, arch, sample, cpus = key(row)
                self.assertEqual(row["rgb_sha256"], control[arch, sample, int(cpus)]["rgb_sha256"])
                self.assertEqual(int(row["grid"]), int(sample == "pitm"))
                grid = sample == "pitm"
                self.assertEqual(row["self_clock"], "worker-cpu" if grid and cpus == "2" else "wall")
                case = [t for t in runs if key(t) == key(row)]
                self.assertEqual([int(t["trial"]) for t in case], list(range(1, TRIALS + 1)))
                for worker in WORKERS:
                    ns, kib = f"{worker}_ns", f"{worker}_kib"
                    self.assertEqual(float(row[ns]), median(int(t[ns]) for t in case))
                    self.assertEqual(int(row[kib]), max(int(t[kib]) for t in case))
                for worker in ("upstream", "rust"):
                    group = [t for t in calls if key(t) == key(row) and t["worker"] == worker]
                    self.assertEqual([int(t["trial"]) for t in group], list(range(1, TRIALS + 1)))
                    for trial in group:
                        measured = {k: int(trial[k]) for k in METER.split()}
                        self.assertEqual(own_time(measured, grid, int(cpus)),
                                         tuple(int(trial[k]) for k in ("solo_ns", "work_ns", "self_ns")))
                    self.assertEqual(float(row[worker + "_self_ns"]), median(int(t["self_ns"]) for t in group))
                ref, new = float(row["upstream_self_ns"]), float(row["rust_self_ns"])
                base, rss = int(row["upstream_kib"]), int(row["rust_kib"])
                self.assertEqual(row["self_speedup"], f"{ref/new:.6f}")
                self.assertEqual(row["saved_percent"], f"{100*(1-rss/base):.4f}")
                self.assertEqual(row["overall_speedup"],
                                 f"{float(row['upstream_ns'])/float(row['rust_ns']):.6f}")
                self.assertEqual(goals(ref, new, base, rss), (True, True))
                self.assertEqual((row["self_ok"], row["memory_ok"], row["both_ok"]), ("1", "1", "1"))


if __name__ == "__main__":
    unittest.main()
