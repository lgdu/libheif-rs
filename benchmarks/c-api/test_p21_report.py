# SPDX-License-Identifier: LGPL-3.0-or-later
from collections import Counter
from contextlib import redirect_stdout
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import p21_report as report


class P21Report(unittest.TestCase):
    def test_icc_rounding_exception_is_limited_to_lcms(self):
        first = dict(reference="Little CMS 2140", pixels="128", max_delta_rgb16="0", intent="0")
        second = dict(first, reference="Little CMS 2160", max_delta_rgb16="4")
        n = report.P21["icc"]
        report.validate_pair("icc", [first] * n, [second] * n)
        for change in (dict(max_delta_rgb16="5"), dict(pixels="127"), dict(intent="1"),
                       dict(reference="libheif")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                report.validate_pair("icc", [first] * n, [dict(second, **change)] * n)
        display = dict(first, direction_or_format="display", pixels="1728")
        report.validate_pair("icc", [display] * n, [display] * n)
        with self.assertRaises(ValueError):
            report.validate_pair("icc", [display] * n, [dict(display, pixels="128")] * n)
        original = dict(first, reference="libheif")
        with self.assertRaises(ValueError):
            report.validate_pair("icc", [original] * n, [dict(original, max_delta_rgb16="1")] * n)

    def test_tile_planes_must_match_on_each_host(self):
        rows = [dict(libheif_planes="same", rust_planes="same", tile=str(i))
                for i in range(report.P21["tiles"])]
        with self.assertRaises(ValueError):
            report.validate_pair("tiles", rows, rows[:-1])
        with self.assertRaises(ValueError):
            report.validate_pair("tiles", rows, rows[::-1])
        rows[-1]["rust_planes"] = "different"
        with self.assertRaises(ValueError):
            report.validate_pair("tiles", rows, rows)

    def test_collect_distinguishes_changed_and_new_reports_from_missing_rows(self):
        with TemporaryDirectory() as directory, patch.object(report, "DOCS", Path(directory)):
            root = Path(directory)
            summary = root / "linux-summary"
            summary.mkdir()
            (root / "p20").mkdir()
            data = b"value\n1\n"
            digest = sha256(data).hexdigest()
            with (root / "p20/regression.csv").open("w") as manifest:
                manifest.write("panel,file,rows,sha256\n")
                for i in range(157):
                    manifest.write(f"linux-summary,{i}.csv,1,{digest}\n")
                    (summary / f"{i}.csv").write_bytes(data)
            (summary / "0.csv").write_bytes(b"value\n2\n")
            for arch in report.ARCHES:
                folder = root / f"reports-{arch}/p21"
                folder.mkdir(parents=True)
                for name, count in report.P21.items():
                    (folder / f"{name}.csv").write_text(
                        "reference,libheif_planes,rust_planes\n" + "libheif,same,same\n" * count)
            with redirect_stdout(StringIO()):
                report.collect(root, summary)
            rows = report.read(summary / "regression.csv")
            self.assertEqual(Counter(r["identical_to_p20"] for r in rows), {"1": 156, "0": 1, "": 12})
            self.assertEqual([r["file"] for r in rows if r["identical_to_p20"] == "0"], ["0.csv"])
            (summary / "0.csv").write_bytes(data + b"2\n")
            with self.assertRaisesRegex(ValueError, "changed panel size"):
                report.collect(root, summary)
            (summary / "0.csv").unlink()
            with self.assertRaises(FileNotFoundError):
                report.collect(root, summary)
