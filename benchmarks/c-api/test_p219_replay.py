# SPDX-License-Identifier: LGPL-3.0-or-later
"""The retained index is a rerun comparison, never an alias of the archive."""

import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import p219_replay


class Replay(unittest.TestCase):
    def test_inventory_and_published_hashes(self):
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            for relative, archive, _ in p219_replay.CHECKS:
                (work / relative).parent.mkdir(exist_ok=True, parents=True)
                (work / relative).write_bytes((p219_replay.DOCS / archive).read_bytes())
            actual = [list(map(str, row)) for row in p219_replay.compare(work)]
        with (p219_replay.DOCS / "p219/retained.csv").open(newline="") as file:
            rows = list(csv.reader(file))
        self.assertEqual(rows[1:], actual)

    @patch.object(p219_replay, "CHECKS", (("one", "one", "reader"),))
    def test_differences_empty_runs_and_aliases_are_refused(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            docs = root / "docs"
            docs.mkdir()
            (root / "reader").touch()
            (docs / "one").write_text("field\n")
            (root / "one").write_text("field\nextra\n")
            with self.assertRaisesRegex(ValueError, "differs"):
                p219_replay.compare(root, docs)
            (root / "one").write_text("field\n")
            with self.assertRaisesRegex(ValueError, "empty"):
                p219_replay.compare(root, docs)
            with self.assertRaisesRegex(ValueError, "separate"):
                p219_replay.compare(docs, docs)
