# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from p23_report import (
    ARCHES,
    PANELS,
    PINNED,
    canonical,
    fingerprint,
    normalize,
    read,
    reconcile,
    unique,
    write,
)


class P23Comparison(unittest.TestCase):
    def test_closed_inventory(self):
        rows = read(PINNED)
        unique(rows, 70, "panel")
        self.assertEqual(set(PANELS), {r["panel"] for r in rows})
        self.assertEqual(10252, sum(n for n, _ in PANELS.values()))
        for row in rows:
            self.assertRegex(row["normalized_sha256"], "^[a-f0-9]{64}$")
            self.assertEqual(PANELS[row["panel"]][0], int(row["rows_per_host"]))

    def test_same_wrong_result_does_not_pass(self):
        name = "p232-base"
        rows = [dict(case=k, packets="24") for k in ("av1", "hevc")]
        pin = fingerprint(canonical(name, rows))
        with tempfile.TemporaryDirectory() as temp, patch.dict(PANELS, {name: PANELS[name]}, clear=True):
            root = Path(temp)
            write(root, "pin", [dict(panel=name, rows_per_host=2, normalized_sha256=pin)])
            files = [root / f"reports-{arch}" / "p23" for arch in ARCHES]

            def check():
                reconcile(root, root / "results", root / "pin.csv")

            for path in files:
                path.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "panel set"):
                check()
            write(files[0], name, rows)
            write(files[1], name, rows[::-1])
            check()
            write(files[1], name, rows[:1] * 2)
            with self.assertRaisesRegex(ValueError, "distinct"):
                check()
            rows[0]["packets"] = "23"
            write(files[1], name, rows)
            with self.assertRaisesRegex(ValueError, "cross-platform"):
                check()
            write(files[0], name, rows)
            with self.assertRaisesRegex(ValueError, "changed normalized"):
                check()

    def test_only_unstable_columns_may_differ(self):
        pool = dict(before_hwm_kib="2000", after_hwm_kib="4500", cap="1024")
        alpha = dict(case="grid", tiles="ps", upstream_flags="0", serial_and_rust="1")
        tasks = dict(
            library="upstream",
            baseline_tasks="1",
            observed_tasks="7",
            final_tasks="1",
            threads="3",
            first="5",
            requested="0",
            factories="5H5A",
            opened="2",
            limits="0",
        )
        camera = dict(axes="q30", axes_max_px="3.59734922e-07", retained_max_px="2.132e-14")
        display = dict(source_max16="0.007232", target_max16="1")
        for name, row, acceptable, invalid, pinned in (
            (
                "p234-pool",
                pool,
                dict(after_hwm_kib="4900"),
                dict(before_hwm_kib="4600"),
                dict(cap="1023"),
            ),
            (
                "p235-parallel-alpha",
                alpha,
                dict(upstream_flags="0,1"),
                dict(upstream_flags="2"),
                dict(serial_and_rust="0"),
            ),
            (
                "p235-pools",
                tasks,
                dict(observed_tasks="8"),
                dict(final_tasks="3"),
                dict(factories="5A5H"),
            ),
            (
                "p235-pools",
                tasks,
                dict(first="6", factories="6H6A", limits="2"),
                dict(first="6"),
                dict(opened="1", factories="5H"),
            ),
            (
                "p235-camera",
                camera,
                dict(axes_max_px="3.59734926e-07"),
                dict(retained_max_px="nan"),
                dict(axes_max_px="3.6e-07"),
            ),
            (
                "p235-display",
                display,
                dict(source_max16="0.008038"),
                dict(source_max16="0.04"),
                dict(target_max16="2"),
            ),
        ):
            with self.subTest(panel=name):
                ref = normalize(name, row)
                self.assertEqual(ref, normalize(name, row | acceptable))
                self.assertNotEqual(ref, normalize(name, row | pinned))
                with self.assertRaises(ValueError):
                    normalize(name, row | invalid)
