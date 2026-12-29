# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from hashlib import sha256
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from p20_presentation import card_kit, check_card_pair


class DisplayCards(unittest.TestCase):
    def test_only_altr_ids_may_change(self):
        def group(*values):
            return b"\0\0\0\x1caltr" + b"".join(n.to_bytes(4, "big") for n in values)
        base = group(0, 4, 2, 1, 3)
        active = group(0, 4, 2, 3, 1)
        check_card_pair(b"ftyp" + base + b"mdat", b"ftyp" + active + b"mdat")
        for a, b in [(base, base), (base, active+b"!"), (base, active[:-1]),
                     (base+base, active+base), (base[:-1], active),
                     (group(0, 4, 1, 1, 3), group(0, 4, 1, 3, 1)),
                     (group(0, 4, 2, 1, 1), group(0, 4, 2, 1, 1))]:
            with self.subTest(a=a, b=b), self.assertRaises(ValueError):
                check_card_pair(a, b)

    def test_kit_only_contains_controls_and_blank_observations(self):
        names = {f"card-{variant}.{ext}" for ext in ("avif", "heic")
                 for variant in ("base", "active", "zero")}
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in names | {"unrelated.heic", "card-personal.avif"}:
                (root / name).write_bytes(name.encode())
            report = root / "report.csv"
            report.write_text("verification\n")
            card_kit(root/"kit.zip", root, report)
            with ZipFile(root/"kit.zip") as z:
                files = names | {"observations.csv", "verification.csv", "README.md"}
                self.assertEqual(set(z.namelist()), files | {"SHA256SUMS"})
                self.assertEqual(set(z.read("SHA256SUMS").decode().splitlines()),
                                 {f"{sha256(z.read(n)).hexdigest()}  {n}" for n in files})
                rows = list(csv.DictReader(StringIO(z.read("observations.csv").decode())))
                self.assertEqual(len(rows), 6)
                self.assertEqual({r.pop("file") for r in rows}, names)
                self.assertTrue(all(set(r.values()) == {""} for r in rows))
