# SPDX-License-Identifier: LGPL-3.0-or-later
from collections import Counter, defaultdict
import csv
from statistics import median
import unittest

from p20_heic import FIELDS, account
from p20_heic_report import KEY, ROLES, ROOT, RUNNERS, SDK_SHA256, TRIALS, controls, goals


class HeicClocks(unittest.TestCase):
    def setUp(self):
        self.grid = dict(wall_ns=100, process_ns=186, caller_ns=50, native_sum_ns=140,
                         native_union_ns=85, native_api_cpu_ns=35, native_child_cpu_ns=98,
                         calls=132, contexts=4, requested=4, children=4, packets=16, planes=12)

    def test_worker_cpu_is_not_counted_in_container_time(self):
        self.assertEqual(account(self.grid, True, 2, True), (15, 53, 53))
        inline = dict(self.grid, requested=0, children=0, native_child_cpu_ns=0, native_api_cpu_ns=133)
        self.assertEqual(account(inline, True, 2, False), (15, 53, 53))
        serial = dict(self.grid, native_sum_ns=85, native_api_cpu_ns=30,
                      native_child_cpu_ns=51, process_ns=98)
        self.assertEqual(account(serial, True, 1, True), (15, 17, 15))

    def test_incomplete_clocks_are_rejected(self):
        for update in (dict(requested=0), dict(children=3), dict(native_child_cpu_ns=0),
                       dict(native_child_cpu_ns=152), dict(native_api_cpu_ns=0),
                       dict(contexts=0), dict(packets=2), dict(planes=9), dict(calls=1),
                       dict(native_sum_ns=84), dict(native_union_ns=100)):
            with self.subTest(update=update), self.assertRaises(ValueError):
                account({**self.grid, **update}, True, 2, True)
        for grid, cpus, upstream in ((True, 1, True), (True, 2, False), (False, 2, True)):
            with self.subTest(args=(grid, cpus, upstream)), self.assertRaises(ValueError):
                account(self.grid, grid, cpus, upstream)


def read(table):
    with (ROOT / f"docs/p20/perf/heic-{table}.csv").open() as f:
        return list(csv.DictReader(f))


def identity(row):
    return tuple(row[k] for k in KEY.split())


class HeicRecord(unittest.TestCase):
    def test_recompute_both_heic_comparisons_from_worker_measurements(self):
        builds, decoded, trials, meters = map(read, ("builds", "decode", "trials", "self-trials"))
        self.assertEqual([(b["runner"], b["arch"]) for b in builds], list(RUNNERS))
        self.assertEqual(len({b["revision"] for b in builds}), 1)
        for b in builds:
            self.assertEqual(b["libde265_rs"], SDK_SHA256[b["arch"]])
            self.assertNotEqual(b["libde265"], b["libde265_rs"])
            self.assertNotEqual(b["libheif"], b["meter_libheif"])
        control = controls()
        cases = {(runner, arch, name, str(n)) for runner, arch in RUNNERS
                 for a, name, n in control if a == arch}
        self.assertEqual(len(cases), 54)
        self.assertEqual(Counter((identity(r), r["worker"]) for r in decoded),
                         Counter((k, role) for k in cases for role in ("rust", "same_codec")))
        scores, clocks = defaultdict(list), defaultdict(list)
        for r in trials:
            scores[identity(r)].append(r)
        for r in meters:
            clocks[identity(r), r["worker"]].append(r)
        self.assertEqual(set(scores), cases)
        self.assertEqual(set(clocks), {(k, role) for k in cases for role in ROLES})
        for records in [*scores.values(), *clocks.values()]:
            self.assertEqual([int(t["trial"]) for t in records], list(range(1, TRIALS + 1)))
        for r in decoded:
            key, worker = identity(r), r["worker"]
            _, arch, sample, cpus = key
            with self.subTest(case=key, worker=worker):
                original = control[arch, sample, int(cpus)]
                for field in ("width", "height", "bits", "rgb_sha256"):
                    self.assertEqual(r[field], original[field])
                grid = sample not in ("flat-64", "gradient-512")
                self.assertEqual(int(r["contexts"]) > 1, grid)
                self.assertEqual(r["self_clock"], "wall" if cpus == "1" else "worker-cpu")
                medians = {}
                for tag, role in (("upstream", "upstream"), ("rust", worker)):
                    ns = median(int(t[role + "_ns"]) for t in scores[key])
                    peak = max(int(t[role + "_kib"]) for t in scores[key])
                    self.assertEqual((float(r[tag + "_ns"]), int(r[tag + "_kib"])), (ns, peak))
                    metrics = []
                    for t in clocks[key, role]:
                        self.assertEqual(t["contexts"], r["contexts"])
                        measured = {k: int(t[k]) for k in FIELDS}
                        own = account(measured, grid, int(cpus), role == "upstream")
                        self.assertEqual(own, tuple(int(t[k]) for k in ("solo_ns", "work_ns", "self_ns")))
                        metrics.append(own)
                    medians[tag] = [*map(median, zip(*metrics, strict=True)), ns, peak]
                    self.assertEqual(float(r[tag + "_self_ns"]), medians[tag][2])
                base, new = medians["upstream"], medians["rust"]
                for i, field in enumerate(("solo_speedup", "cpu_speedup", "self_speedup", "overall_speedup")):
                    self.assertEqual(r[field], f"{base[i]/new[i]:.6f}")
                self.assertEqual(r["saved_percent"], f"{100*(1-new[4]/base[4]):.4f}")
                speed, rss = goals(base[2], new[2], base[4], new[4])
                self.assertEqual(tuple(int(r[f]) for f in ("self_ok", "memory_ok", "both_ok")),
                                 (speed, rss, speed and rss))
                self.assertTrue(speed)
                if worker == "rust" or sample.startswith("phone-"):
                    self.assertTrue(rss)
        self.assertEqual(Counter((r["worker"], r["memory_ok"]) for r in decoded),
                         {("rust", "1"): 54, ("same_codec", "1"): 35, ("same_codec", "0"): 19})
        self.assertTrue(any(float(r["overall_speedup"]) < 2 and r["both_ok"] == "1" for r in decoded))


if __name__ == "__main__":
    unittest.main()
