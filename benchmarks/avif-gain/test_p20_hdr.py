# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p20_hdr import CLOCK, CONTEXTS, GRID, check_meter, summarize, values
from p20_hdr_report import LINKS, TRIALS, check_build, controls, panel_keys, verify_row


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
