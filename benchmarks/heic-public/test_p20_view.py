# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
import json
from pathlib import Path
import tempfile
import unittest

from view_p20 import DATA, check_heic_pairs, collect, local_photos, render, summary
from p20_residency import ENGINES, SIZES, STAGES, check_stages


class P20Dashboard(unittest.TestCase):
    def test_main_panel_and_separate_controls(self):
        rows = collect()
        main = [r for r in rows if r["group"] in ("heic", "avif", "hdr")]
        self.assertEqual(len(main), 180)
        self.assertEqual(len(rows) - len(main), 54 + 18 + 32 + 2 * (32 + 52))
        client = [r for r in rows if r["group"].startswith("c-")]
        sdk = [r for r in rows if r["group"].startswith("sdk-")]
        self.assertEqual(len(client), 32)
        self.assertEqual(len(sdk), 32)
        def keys(values):
            return {(r["host"], r["cpus"], r["name"], r["w"], r["h"]) for r in values}
        self.assertEqual(keys(client), keys(sdk))
        installed = [r for r in rows if r["group"].startswith("installed-")]
        self.assertEqual(len(installed), 52)
        for pair, peer in [(installed, "plain-"), (sdk, "smallc-")]:
            plain = [r for r in rows if r["group"].startswith(peer)]
            self.assertEqual(len(pair), len(plain))
            self.assertEqual(keys(pair), keys(plain))
        self.assertEqual(keys(installed), keys(r for r in main if r["host"] != "private"
                                              and r["group"] in ("heic", "avif")))
        self.assertEqual({r["host"] for r in client}, {"x86", "arm"})
        self.assertFalse(any(r["group"] == "apple" for r in rows))
        self.assertTrue(all(r["speed"] and r["memory"] for r in main))
        self.assertTrue(any(r["src"][2] < 2 * r["dst"][2] for r in main))
        for host in ("x86", "arm", "private"):
            self.assertEqual(sum(r["host"] == host for r in main), 60)
        html = render(rows)
        self.assertNotIn("@P20_DATA@", html)
        dataset = html.split('id="data">')[1].split("</script>")[0]
        self.assertEqual(json.loads(dataset), rows)

    def test_comparing_heic_backends_requires_one_baseline_and_identical_pixels(self):
        with (DATA / "heic-decode.csv").open() as f:
            rows = list(csv.DictReader(f))
        check_heic_pairs(reversed(rows))
        a, b = rows[:2]
        self.assertNotEqual(a["worker"], b["worker"])
        check_heic_pairs([a, b])
        for invalid in ([a], [b, b], [a, b, b], [a, dict(b, worker="other")]):
            with self.assertRaises(ValueError):
                check_heic_pairs(invalid)
        for name in ("runner", "arch", "sample", "cpus", "bits", "width", "height", "rgb_sha256",
                     "contexts", "self_clock", "upstream_self_ns", "upstream_kib", "upstream_ns"):
            with self.subTest(field=name), self.assertRaisesRegex(ValueError, "HEIC"):
                check_heic_pairs([a, dict(b, **{name: "changed"})])

    def test_residency_is_paired_and_kept_out_of_scores(self):
        panels = collect()
        clients = [r for r in panels if "snapshots" in r]
        self.assertEqual(len(clients), 200)
        self.assertTrue(all(r["group"].startswith(("installed-", "sdk-", "c-", "smallc-", "plain-"))
                            for r in clients))
        with (DATA / "sdk-images-stages.csv").open() as f:
            data = list(csv.DictReader(f))[:12]
        with (DATA / "sdk-images-decode.csv").open() as f:
            row = next(csv.DictReader(f))
        view = next(r for r in clients if r["group"].startswith("installed-"))
        self.assertEqual(view["snapshots"], check_stages(row, data))
        for i, engine in enumerate(ENGINES):
            for j, step in enumerate(STAGES.values()):
                original = data[i*6+j]
                self.assertEqual((original["stage"], original["engine"]), (step, engine))
                self.assertEqual(view["snapshots"][engine][j], [int(original[k]) for k in SIZES])
        self.assertEqual([view["src"][1], view["dst"][1]],
                         [int(row[k+"_peak_kib"]) for k in ENGINES])
        for changes in (data[:-1], data[::-1], [dict(data[0], path="other"), *data[1:]],
                        [dict(data[0], other_kib="-4"), *data[1:]]):
            with self.assertRaises(ValueError):
                check_stages(row, changes)

    def test_table_cannot_hide_a_failed_threshold_or_change_a_ratio(self):
        with (DATA / "hdr-decode.csv").open() as f:
            row = next(csv.DictReader(f))
        for change in ({"both_ok": "0"}, {"overall_speedup": "2"}, {"saved_percent": "30"},
                       {"rust_kib": "NaN"}, {"rust_self_ns": "-1"}, {"case": "</script>"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                summary({**row, **change}, "hdr", "example")

    def test_optional_photo_scores_require_pairs_and_omit_unrelated_fields(self):
        with (DATA / "hdr-decode.csv").open() as f:
            row = next(csv.DictReader(f))
        row.update(sample="P01", private_data="exclude-this-value")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "decode.csv"

            def pack(name, cpus, **parallel):
                with path.open("w", newline="") as f:
                    writer = csv.DictWriter(f, list(row))
                    writer.writeheader()
                    for n in cpus:
                        item = dict(row, sample=name, cpus=n, clock="wall" if n == 1 else "process")
                        if n == 4:
                            item.update(parallel)
                        writer.writerow(item)

            pack("P01", [1, 4])
            result = local_photos(path, "a"*40)
            self.assertEqual([x["cpus"] for x in result], [1, 4])
            self.assertNotIn("exclude-this-value", render(result))
            for name, cpus in [("file", [1, 4]), ("P01", []), ("P01", [1]), ("P01", [1, 4, 4])]:
                pack(name, cpus)
                with self.assertRaises(ValueError):
                    local_photos(path, "a"*40)
            for change in ({"clock": "wall"}, {"width": int(row["width"]) + 1}, {"height": 0}):
                pack("P01", [1, 4], **change)
                with self.subTest(change=change), self.assertRaises(ValueError):
                    local_photos(path, "a"*40)
