# SPDX-License-Identifier: LGPL-3.0-or-later
"""Check P7 CLI scheduling without invoking the codecs."""
from contextlib import redirect_stderr
import csv
from io import StringIO
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import p7


class AlphaSchedule(unittest.TestCase):
    def schedule(self, *options):
        def record(job, output, batch, cpu):
            case, fmt, size, pattern, lossless, path = job
            return dict(case=case, fmt=fmt, size=size, pattern=pattern, lossless=lossless,
                        path=path, batch=batch, cpu=cpu)

        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder) / "reports"
            argv = ["p7.py", "--output", str(dest), "--cpus", "1,2,3,4", *options]
            with patch.object(sys, "argv", argv), patch.object(p7, "measure", record), \
                    patch.object(p7.os, "sched_getaffinity", return_value={1, 2, 3, 4}):
                p7.main()
            with (dest / "summary.csv").open(newline="", encoding="utf-8") as f:
                return list(csv.DictReader(f))

    def test_owned_decodes_keep_full_suite_lanes_and_batch_order(self):
        for options, count, full_count in [((), 16, 112), (("--hd",), 4, 24)]:
            with self.subTest(options=options):
                full = self.schedule(*options)
                owned = self.schedule(*options, "--owned-alpha-only")
                self.assertEqual(len(full), full_count)
                self.assertEqual(len(owned), count)
                self.assertEqual(owned, [r for r in full if r["case"].endswith("-decode")
                                         and r["path"] == "alpha-planar"])
                self.assertEqual(self.schedule(*options, "--reuse-only"),
                                 [r for r in full if r["path"] == "alpha-planar-into"])
                for case, cpu in (("heic-decode", "2"), ("avif-decode", "4")):
                    lane = [r for r in owned if r["case"] == case]
                    self.assertEqual({r["cpu"] for r in lane}, {cpu})
                    pairs = [(r["fmt"], r["size"], r["lossless"], r["batch"]) for r in lane]
                    fixtures = ([("yuv420p10le", "1920x1080", "False")] if options else
                                [(fmt, size, mode) for fmt, size in (("yuv420p10le", "640x360"),
                                                                    ("yuv444p12le", "321x181"))
                                 for mode in ("False", "True")])
                    self.assertEqual(pairs, [(*f, "1") for f in fixtures] +
                                     [(*f, "2") for f in reversed(fixtures)])

    def test_owned_and_reuse_are_mutually_exclusive(self):
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit) as error:
            self.schedule("--owned-alpha-only", "--reuse-only")
        self.assertEqual(error.exception.code, 2)
