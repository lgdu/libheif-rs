# SPDX-License-Identifier: LGPL-3.0-or-later
import unittest

from p20_layers import TRIALS, account, score
from p20_report import aggregate, checked


def clock(role):
    original = role == "A"
    return dict(wall_ns=400 if original else 300, process_ns=620 if original else 310,
                caller_ns=260, native_sum_ns=200, native_union_ns=200,
                native_api_cpu_ns=210, native_child_cpu_ns=210 if original else 0,
                calls=120, contexts=5, requested=5 if original else 0, children=5 if original else 0,
                packets=12, planes=13)


def trials(n):
    data = []
    for i in range(TRIALS):
        for group in ("AD", "DA")[i % 2]:
            t = clock(group)
            data.append(dict(t, **account(t, n, group == "A"), group=group, trial=i+1,
                             ns=100 if group == "A" else 130, peak_kib=100 if group == "A" else 70))
    return data


class AppleLayers(unittest.TestCase):
    def test_rebuild_anonymous_results_from_both_trial_files(self):
        checks = [dict(name="P01", width="8", height="8", headroom="2.5", layers_sha256="local")]
        raw = [dict(t, sample="P01", cpus=1, width=8, height=8) for t in trials(1)]
        full = [dict(name="P01", group=t["group"], round=t["trial"], ns=t["ns"],
                     peak_kib=t["peak_kib"]) for t in raw]
        rows, actual = checked(full, raw, checks, 1)
        self.assertEqual(actual, raw)
        self.assertEqual(aggregate(rows)["both_ok"], 1)
        self.assertEqual(aggregate(rows)["saved_percent_geomean"], "30.000000")
        self.assertNotIn("headroom", rows[0])
        self.assertNotIn("layers_sha256", rows[0])
        for edit in ({"path": "private"}, {"ns": 101}, {"sample": "P02"}, {"cpus": 4}):
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                checked(full, [dict(raw[0], **edit), *raw[1:]], checks, 1)

    def test_exact_thresholds_and_independent_display_clock(self):
        for n in (1, 4):
            rows = trials(n)
            result = score(rows, n)
            self.assertEqual(result["both_ok"], 1)
            self.assertEqual(result["self_speedup"], "2.000000")
            self.assertLess(float(result["overall_speedup"]), 1)
            rows[1]["peak_kib"] += 1
            self.assertEqual(score(rows, n)["both_ok"], 0)
            rows[1]["peak_kib"] -= 1
            for r in rows:
                if r["group"] == "D":
                    r["wall_ns"] += 1
                    r.update(account(r, n, False))
            self.assertEqual(score(rows, n)["self_ok"], int(n == 4))

    def test_reject_changed_layer_count_incomplete_pairs_and_precomputed_time(self):
        for update in ({"planes": 11}, {"trial": 8}, {"group": "A"},
                       {"self_ns": 10}, {"peak_kib": 0}):
            rows = trials(1)
            rows[-2].update(update)
            with self.subTest(update=update), self.assertRaises(ValueError):
                score(rows, 1)
        with self.assertRaises(ValueError):
            score(trials(4)[:-1], 4)

    def test_monochrome_planes_and_overlap(self):
        t = dict(clock("A"), native_sum_ns=350)
        self.assertEqual(account(t, 4, True), dict(solo_ns=200, work_ns=200, self_ns=200))
        with self.assertRaises(ValueError):
            account(t, 1, True)
        for update in ({"planes": 5}, {"planes": 12}, {"planes": 15},
                       {"calls": -1}, {"packets": 0}, {"native_child_cpu_ns": 0},
                       {"native_api_cpu_ns": 600}, {"children": 4}, {"native_union_ns": 401}):
            with self.subTest(update=update), self.assertRaises(ValueError):
                account(dict(t, **update), 4, True)
