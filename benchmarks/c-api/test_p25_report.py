# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory
import unittest

import p25_report as p


class Profiles(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / "new"
        for host in p.ARCHES:
            for folder, panels in self.directories(host):
                folder.mkdir(parents=True)
                for name in panels:
                    file = f"p25-{name}.csv"
                    copyfile(p.DOCS / "p25" / file, folder / file)

    def directories(self, host):
        return [(self.root / f"reports-{host}/p25", p.MAIN),
                (self.root / f"provisional-{host}", p.PROVISIONAL)]

    def test_native_subset(self):
        summary = p.pair(self.root, None, self.out)
        self.assertEqual(len(summary), 19)
        self.assertEqual(sum(r["identical_rows"] for r in summary), 2744)
        self.assertTrue((self.out / "p25-native.csv").exists())
        with self.assertRaises(ValueError):
            p.pair(self.root, self.root / "no-htj2k", self.out)

    def test_two_platforms_cannot_share_a_regression(self):
        for host in p.ARCHES:
            folder, _ = self.directories(host)[0]
            data = p.read(folder / "p25-player.csv")
            data[0]["rust_duration"] = "13"
            p.write(folder, "p25-player", data)
        with self.assertRaisesRegex(ValueError, "rust_duration"):
            p.pair(self.root, None, self.out)

    def test_duplicate_key(self):
        folder, _ = self.directories("aarch64")[0]
        rows = p.read(folder / "p25-epochs.csv")
        rows[-1] = rows[0]
        p.write(folder, "p25-epochs", rows)
        with self.assertRaisesRegex(ValueError, "distinct"):
            p.pair(self.root, None, self.out)

    def test_preserve_both_complete_encoder_profiles(self):
        for host in p.ARCHES:
            folder, _ = self.directories(host)[1]
            data = p.read(folder / "p25-parameters.csv")
            for row in data:
                if row["line"] in p.AOM_382:
                    row["values"] = p.AOM_382[row["line"]]
            p.write(folder, "p25-parameters", data)
        summary = p.pair(self.root, None, self.out)
        params, = [r for r in summary if r["panel"] == "parameters"]
        for host in p.ARCHES:
            self.assertEqual(params[host + "_vs_local"], 7)
            self.assertEqual(p.read(self.out / f"p25-parameters-{host}.csv"), data)
        # Mixing the legacy rejection with the new readback must fail.
        next(r for r in data if r["line"] == "221")["values"] = "tune,iq"
        p.write(folder, "p25-parameters", data)
        with self.assertRaisesRegex(ValueError, "221"):
            p.pair(self.root, None, self.out)

    def test_geotiff_cannot_diverge_even_with_both_caches_present(self):
        folder, _ = self.directories("x86_64")[1]
        data = p.read(folder / "p25-build.csv")
        for row in data:
            if row["name"] == "WITH_GEOTIFF":
                row["libheif"], row["rust"] = "OFF", "ON"
        p.write(folder, "p25-build", data)
        with self.assertRaisesRegex(ValueError, "WITH_GEOTIFF"):
            p.pair(self.root, None, self.out)
