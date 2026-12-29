# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
import json
import unittest

from view_p20 import DATA, collect, render, summary


class P20Dashboard(unittest.TestCase):
    def test_main_panel_and_separate_controls(self):
        rows = collect()
        main = [r for r in rows if r["group"] in ("heic", "avif", "hdr")]
        self.assertEqual(len(main), 180)
        self.assertEqual(len(rows) - len(main), 54 + 18)
        self.assertTrue(all(r["speed"] and r["memory"] for r in main))
        self.assertTrue(any(r["src"][2] < 2 * r["dst"][2] for r in main))
        for host in ("x86", "arm", "private"):
            self.assertEqual(sum(r["host"] == host for r in main), 60)
        html = render(rows)
        self.assertNotIn("@P20_DATA@", html)
        dataset = html.split('id="data">')[1].split("</script>")[0]
        self.assertEqual(json.loads(dataset), rows)

    def test_table_cannot_hide_a_failed_threshold_or_change_a_ratio(self):
        with (DATA / "hdr-decode.csv").open() as f:
            row = next(csv.DictReader(f))
        for change in ({"both_ok": "0"}, {"overall_speedup": "2"}, {"saved_percent": "30"},
                       {"rust_kib": "NaN"}, {"rust_self_ns": "-1"}, {"case": "</script>"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                summary({**row, **change}, "hdr", "example")
