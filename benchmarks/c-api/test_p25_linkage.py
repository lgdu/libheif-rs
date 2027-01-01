# SPDX-License-Identifier: LGPL-3.0-or-later
import csv
from pathlib import Path
import unittest
from unittest.mock import patch

import p201_linkage as linkage
from p219_sdks import symbol_table


class HeaderObjects(unittest.TestCase):
    def setUp(self):
        with (linkage.ROOT / "docs/c-abi-rust.csv").open() as stream:
            self.stable = "".join(f"00 {'T' if r['elf_type'] == 'FUNC' else 'R'} {r['name']}\n"
                                  for r in csv.DictReader(stream))
        self.data = "".join(f"00 D {name}\n" for name in sorted(linkage.PLUGIN_DATA))

    def check(self, archive, extra, enabled=True):
        with patch.multiple(linkage, APPLE=False, WINDOWS=False), \
             patch.object(linkage, "symbols", return_value=self.stable + extra):
            return linkage.check_symbols(Path("libheif"), archive, archive_plugin_data=enabled)

    def test_archive_is_explicit(self):
        self.assertEqual(len(self.check(True, self.data)), 469)
        self.assertEqual(len(self.check(False, "")), 466)
        self.assertEqual(len(self.check(True, "", False)), 466)
        for static, enabled in [(False, True), (False, False), (True, False)]:
            with self.assertRaises(ValueError):
                self.check(static, self.data, enabled)

    def test_exact_names_and_writable_definitions(self):
        self.assertEqual(symbol_table(self.data), dict.fromkeys(linkage.PLUGIN_DATA, "D"))
        for extra in ["", self.data * 2, self.data + "00 D heif_extra\n",
                      *(self.data.replace(" D ", f" {kind} ", 1) for kind in "BRTS")]:
            with self.assertRaises(ValueError):
                self.check(True, extra)


if __name__ == "__main__":
    unittest.main()
