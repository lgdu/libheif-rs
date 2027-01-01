# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from p25_archive import SUMMARIES, PUBLISH, compare, supplement


class Archive(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.left = Path(tmp.name) / "host"
        self.right = Path(tmp.name) / "replay"
        for root in (self.left, self.right):
            root.mkdir()

    def test_require_two_complete_independent_inventories(self):
        for artifact, local, count, name in SUMMARIES:
            for path in (self.left / artifact, self.right / local):
                path.mkdir()
                for i in range(count):
                    label = name if name and i == 0 else f"{i}.csv"
                    (path / label).write_text(f"id\n{i}\n")
        rows, keep = compare(self.left, self.right)
        self.assertEqual((len(rows), len(keep)), (51, 5))
        target = self.right / "p25-native/p25-native.csv"
        target.write_text("id\nchanged\n")
        with self.assertRaisesRegex(ValueError, "replay differs"):
            compare(self.left, self.right)
        target.unlink()
        (self.right / "p25-native/other.csv").write_text("id\n0\n")
        with self.assertRaisesRegex(ValueError, "inventory"):
            compare(self.left, self.right)
        (self.left / "p25-native/p25-native.csv").rename(self.left / "p25-native/other.csv")
        with self.assertRaisesRegex(ValueError, "missing"):
            compare(self.left, self.right)

    def test_never_reuse_an_observation_that_changed(self):
        for name in sorted(PUBLISH) + [f"case-{i}" for i in range(35 - len(PUBLISH))]:
            for folder in (self.left, self.right):
                (folder / f"{name}.csv").write_text("cell\n42\n")
        current = self.left / "case-1.csv"
        current.write_text("cell\n43\n")
        rows, fresh = supplement(self.left, self.right)
        previous = {item["table"]: item for item in rows}
        self.assertEqual(previous["case-0.csv"]["path"], "p24/case-0.csv")
        self.assertEqual(previous[current.name]["path"], "p25/case-1.csv")
        self.assertEqual(len(fresh), 1 + len(PUBLISH))
        self.assertIn(current, fresh)
        current.unlink()
        with self.assertRaisesRegex(ValueError, "inventory"):
            supplement(self.left, self.right)


class InitialFailure(unittest.TestCase):
    def test_identify_all_changed_player_fields_by_sample(self):
        from p219_report import DOCS, read
        from p25_history import compare_seek

        rows = read(DOCS / "p23/p232-entry.csv")
        first = read(DOCS / "p24/gst-preflight-x86_64.csv")
        self.assertEqual(list(compare_seek(rows, rows[::-1])), [])
        changes = list(compare_seek(rows, first[::-1]))
        self.assertEqual([r for r in changes if r["first"]], [
            dict(file="switches-stsd-flat.mp4", target_ms="80", field="gst", reference="match", first="no-output")
        ])
        self.assertEqual(len(changes), 5)
        first[-1]["reference_sha256"] = "wrong"
        self.assertIn("reference_sha256", {c["field"] for c in compare_seek(rows, first)})
        first[-1].pop("ffmpeg")
        with self.assertRaisesRegex(ValueError, "columns"):
            list(compare_seek(rows, first))
        with self.assertRaisesRegex(ValueError, "distinct"):
            list(compare_seek(rows, first[:-1]))
        with self.assertRaisesRegex(ValueError, "distinct"):
            list(compare_seek(rows, first[:-1] + first[:1]))
        first[-1]["file"] = "extra.mov"
        with self.assertRaisesRegex(ValueError, "cases"):
            list(compare_seek(rows, first))
