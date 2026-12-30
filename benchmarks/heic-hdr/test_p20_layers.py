# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from p20_layers import TRIALS, account, score
from p20_report import aggregate, checked, verify, write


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
    def test_replay_export_without_images_or_codecs(self):
        raw, details, summary = [], [], []
        for n in (1, 4):
            panel = []
            for idx, name in enumerate(("P01", "P02")):
                batch = trials(n)
                if idx:
                    batch = [batch[pos ^ 1] for pos in range(len(batch))]
                info = dict(sample=name, cpus=n, width=8+idx, height=8)
                raw.extend(dict(info, **t) for t in batch)
                panel.append(dict(info, **score(batch, n)))
            details.extend(panel)
            summary.append(aggregate(panel))
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            for name, rows in (("decode", details), ("aggregate", summary), ("trials", raw)):
                write(base / (name + ".csv"), rows)
            self.assertEqual(verify(base), summary)
            # Full elapsed time is slower in both panels. This is still a pass.
            self.assertEqual([r["both_ok"] for r in summary], [2, 2])
            for name, rows, edits in (("decode", details, {"memory_ok": 0}),
                                      ("aggregate", summary, {"samples": 1}),
                                      ("trials", raw, {"self_ns": 1}),
                                      ("trials", raw, {"group": "D"}),
                                      ("trials", raw, {"peak_kib": 900})):
                with self.subTest(name=name, edits=edits), self.assertRaises(ValueError):
                    write(base / (name + ".csv"), [dict(rows[0], **edits), *rows[1:]])
                    verify(base)
                write(base / (name + ".csv"), rows)
            for changed in (raw[:-1], raw[2 * TRIALS:], raw[:2 * TRIALS] * 4,
                            [dict(t, height=99) if t["cpus"] == 4 else t for t in raw]):
                with self.assertRaises(ValueError):
                    write(base / "trials.csv", changed)
                    verify(base)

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
