# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from p14_report import stages
from p13_report import AVIF
from test_p13_report import synthetic


def measurements():
    r = synthetic("x86_64")
    r.update(date="2026-12-27", avif_worker="e"*64, profile_workers={"p13": "a"*64, "current": "b"*64})
    r["links"]["upstream"].update(container="d"*64, worker="e"*64)
    r["links"]["rust"]["worker"] = "a"*64
    r["stages"] = {k: {"p13": [[189, 170, 105, 78]]*12, "current": [[123, 114, 105, 14]]*12}
                   for k in AVIF}
    return r


class StageReport(unittest.TestCase):
    def test_serial_diagnostics(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            stages([measurements()], root)
            with (root / "stages.csv").open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), 8)
            for r in rows:
                self.assertEqual(r["upstream_over_dav1d"], "1.9048")
                self.assertEqual(float(r["other_ns"]), 6 if r["version"] == "p13" else 4)

    def test_diagnostic_mismatches(self):
        with TemporaryDirectory() as tmp:
            for error in ("missing", "overlap", "production"):
                r = measurements()
                if error == "missing":
                    r["stages"]["fox-8"]["current"].pop()
                if error == "overlap":
                    r["stages"]["pitm"]["p13"][0] = [20, 20, 15, 6]
                if error == "production":
                    r["avif_worker"] = r["profile_workers"]["current"]
                with self.assertRaises(ValueError):
                    stages([r], Path(tmp))
