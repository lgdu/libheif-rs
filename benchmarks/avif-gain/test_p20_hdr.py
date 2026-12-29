# SPDX-License-Identifier: LGPL-3.0-or-later
from collections import defaultdict
import csv
from pathlib import Path
from statistics import median
import unittest

from p20_hdr import CLOCK, CONTEXTS, GRID, check_meter, summarize, values
from p20_hdr_report import (DETAIL, LINKS, PREFIX, RUNNERS, TRIALS, check_build,
                            controls, panel_keys, verify_row)


def trial(own=100, ns=200, peak=100, contexts=2):
    return dict(ns=ns, kib=peak, wall_ns=own + 100, process_ns=own + 120,
                caller_ns=own + 100, dav1d_sum_ns=100, dav1d_union_ns=100,
                dav1d_cpu_ns=120, calls=18 * contexts, callbacks=0, contexts=contexts,
                max_threads=1, pools=0, children=0, child_ns=0)


class HdrClocks(unittest.TestCase):
    def test_library_and_peak_only(self):
        # Slower full composition still passes if both requested metrics do.
        a = trial(200, ns=100)
        d = trial(100, ns=200, peak=70)
        row = dict(case="L1", cpus=1, trials={"reference": [a], "rust": [d]})
        result = summarize(row)
        self.assertTrue(result["both_ok"])
        self.assertEqual(result["overall_speedup"], 0.5)
        row["trials"]["rust"] = [d, dict(d, kib=71), d]
        self.assertFalse(summarize(row)["memory_ok"])
        row["trials"]["rust"] = [trial(101, ns=1, peak=1)]
        self.assertFalse(summarize(row)["self_ok"])

    def test_grid_work_and_native_children_do_not_overlap_twice(self):
        a = dict(trial(contexts=6), dav1d_sum_ns=170, child_ns=15, children=4,
                 max_threads=2, pools=2)
        self.assertEqual(values(a, "A3", 2), dict(solo_ns=100, cpu_ns=85, self_ns=85))
        with self.assertRaises(ValueError):
            values(a, "A3", 1)
        with self.assertRaises(ValueError):
            values(dict(a, children=0), "A3", 2)
        with self.assertRaises(ValueError):
            values(dict(a, child_ns=110), "A3", 2)
        with self.assertRaises(ValueError):
            values(dict(a, contexts=3), "A4", 2)

    def test_exact_diagnostics(self):
        fields = " ".join(str(trial()[k]) for k in CLOCK)
        msg = f"AVIF_LAYERS {fields}".encode()
        self.assertEqual(check_meter(msg, "L5", 1)["contexts"], 2)
        for invalid in (msg + b" 99", b"AVIF_SELF " + msg, msg.rsplit(b" ", 1)[0]):
            with self.assertRaises(ValueError):
                check_meter(invalid, "L1", 1)
        for change in ({"contexts": 1}, {"max_threads": 3}, {"wall_ns": 100},
                       {"calls": 1}, {"dav1d_cpu_ns": 0}, {"callbacks": -1}):
            with self.assertRaises(ValueError):
                values(dict(trial(), **change), "L1", 1)

    def test_historical_panel(self):
        self.assertEqual(len(CONTEXTS), 17)
        self.assertEqual(GRID, {"A1", "A2", "A3", "P", "S", "T"})
        self.assertEqual(CONTEXTS["A1"], 25)
        self.assertEqual(CONTEXTS["A2"], 28)

    def test_q90_grid_variants_use_disjoint_decoding_budgets(self):
        expected = controls()
        self.assertEqual(len(expected), 20)
        for n in (2, 4):
            main, extra = panel_keys(n, False), panel_keys(n, True)
            self.assertEqual((len(main), len(extra)), (34, 6))
            self.assertFalse(main & extra)
            for case in ("S", "P", "T"):
                self.assertEqual({(d, e) for c, d, e in main | extra if c == case},
                                 {(1, n), (n, 1), (1, 1), (n, n)})
                self.assertNotEqual(expected[case, "single"]["file_sha256"],
                                    expected[case, "parallel"]["file_sha256"])

    def test_legacy_pixel_hashes_and_all_trials_are_required(self):
        c = controls()["L1", "public"]
        row = dict(c, cpus=1, trials={"reference": [trial(200)] * TRIALS,
                                     "rust": [trial(100, peak=70)] * TRIALS})
        self.assertTrue(verify_row(row, c)["both_ok"])
        for k in ("file_sha256", "full_sha256", "layers_sha256", "width", "gain_depth"):
            with self.assertRaises(ValueError):
                verify_row(dict(row, **{k: "other"}), c)
        row["trials"]["rust"].pop()
        with self.assertRaises(ValueError):
            verify_row(row, c)

    def test_measurement_workers_share_dav1d_and_isolate_the_meter(self):
        def digest(n):
            return f"{n:064x}"
        links = {k: {name: digest({"dav1d": 1, "aom": 2, "avif_meter": 3}.get(
            name, i + (10 if name == "worker" else 20))) for name in names}
                 for i, (k, names) in enumerate(LINKS.items())}
        panel = dict(arch="aarch64", commit="1"*40, rustc="rustc 1.85.0 (test)",
                     pool=[0, 1], warmups=2, rounds=12, links=links)
        check_build(panel, "aarch64", 2)
        links["full_rust"]["avif_meter"] = digest(3)
        with self.assertRaises(ValueError):
            check_build(panel, "aarch64", 2)
        del links["full_rust"]["avif_meter"]
        links["layers_rust"]["dav1d"] = digest(7)
        with self.assertRaises(ValueError):
            check_build(panel, "aarch64", 2)


class HdrRecord(unittest.TestCase):
    def test_replay_all_hdr_pairs_including_fixed_grid_bitstreams(self):
        def read(name):
            path = Path(__file__).resolve().parents[2] / f"docs/p20/perf/hdr-{name}.csv"
            with path.open() as f:
                return list(csv.DictReader(f))

        def identity(r):
            return tuple(r[k] for k in PREFIX.split())

        builds = read("builds")
        self.assertEqual([(b["runner"], b["arch"]) for b in builds], [m[:2] for m in RUNNERS])
        self.assertEqual(len({b["revision"] for b in builds}), 1)
        for b, (_, _, n) in zip(builds, RUNNERS, strict=True):
            self.assertEqual((b["warmups"], b["trials"]), ("2", "12"))
            self.assertEqual(len(set(b["cpus"].split("+"))), n)
            self.assertNotEqual(b["libheif"], b["meter_libheif"])
        for name in ("dav1d", "aom"):
            self.assertEqual(builds[1][name], builds[2][name])
            self.assertNotEqual(builds[0][name], builds[1][name])
        raw = defaultdict(list)
        for t in read("trials"):
            raw[identity(t), t["engine"]].append(t)
        known = controls()
        for cross, name in enumerate(("decode", "grid-cross")):
            rows = read(name)
            expected = {(host, arch, case, str(n), str(enc))
                        for host, arch, limit in RUNNERS
                        for case, n, enc in panel_keys(limit, cross)}
            self.assertEqual(len(rows), (102, 18)[cross])
            self.assertEqual({identity(r) for r in rows}, expected)
            for row in rows:
                key = identity(row)
                with self.subTest(case=key):
                    _, _, case, cpus, enc = key
                    variant = {"0": "public", "1": "single"}.get(enc, "parallel")
                    expected = known[case, variant]
                    for k in DETAIL.split():
                        self.assertEqual(row[k], expected[k])
                    parallel_grid = case in GRID and cpus != "1"
                    self.assertEqual(row["clock"], "process" if parallel_grid else "wall")
                    measurements = []
                    for engine in ("reference", "rust"):
                        trials = raw.pop((key, engine))
                        self.assertEqual([int(t["trial"]) for t in trials], list(range(1, TRIALS + 1)))
                        for t in trials:
                            # Recompute from the recorded boundaries, independently
                            # of the JSON-to-CSV report and scoring functions.
                            solo = int(t["wall_ns"]) - int(t["dav1d_union_ns"])
                            work = int(t["process_ns"]) - int(t["dav1d_cpu_ns"]) - int(t["child_ns"])
                            self.assertGreater(min(solo, work), 0)
                            self.assertEqual((solo, work, work if parallel_grid else solo),
                                             tuple(int(t[k]) for k in ("solo_ns", "cpu_ns", "self_ns")))
                            self.assertEqual(int(t["contexts"]), CONTEXTS[case])
                            self.assertLessEqual(int(t["max_threads"]), 1 if engine == "reference" else int(cpus))
                        m = [median(int(t[k]) for t in trials)
                             for k in ("self_ns", "solo_ns", "cpu_ns", "ns")]
                        m.append(max(int(t["kib"]) for t in trials))
                        self.assertEqual((m[0], m[3], m[4]), tuple(
                            float(row[f"{engine}_{k}"]) for k in ("self_ns", "ns", "kib")))
                        measurements.append(m)
                    base, rust = measurements
                    for i, k in enumerate(("self", "solo", "cpu", "overall")):
                        self.assertEqual(row[k + "_speedup"], f"{base[i]/rust[i]:.6f}")
                    self.assertEqual(row["saved_percent"], f"{100*(1-rust[4]/base[4]):.4f}")
                    speed, memory = base[0] >= 2*rust[0], 10*rust[4] <= 7*base[4]
                    self.assertEqual(tuple(int(row[f]) for f in ("self_ok", "memory_ok", "both_ok")),
                                     (speed, memory, speed and memory))
        self.assertFalse(raw)
