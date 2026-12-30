# SPDX-License-Identifier: LGPL-3.0-or-later
"""Keep MinGW import slots distinct from the static C provider."""
from pathlib import Path
import unittest
from unittest.mock import patch

from p201_linkage import check_imports


class MinGWImports(unittest.TestCase):
    library = Path("moved lib/libheif.dll.a")
    expected = {"heif_init": "FUNC", "heif_error_success": "OBJECT"}
    imports = """heif_dll_d000001.o:
0000000000000000 I heif_dll_iname
0000000000000000 I __imp_heif_error_success
0000000000000000 I __imp_heif_init
0000000000000000 T heif_init
"""

    def check(self, definitions):
        with patch("p201_linkage.symbols", return_value=definitions) as read:
            check_imports(self.library, self.expected)
            read.assert_called_once_with(self.library, True)

    def test_function_and_data(self):
        self.check(self.imports)

    def test_incomplete_duplicate_or_wrong_archive(self):
        for definitions in (
            self.imports.replace("__imp_heif_error_success", "unused"),
            self.imports.replace("T heif_init", "T omitted"),
            self.imports + "0000 I __imp_heif_init\n",
            self.imports + "0000 T heif_error_success\n",
            self.imports + "0000 I __imp_heif_extra\n",
            "0000 R heif_error_success\n0000 T heif_init\n",
        ):
            with self.subTest(definitions=definitions), self.assertRaisesRegex(ValueError, "import mismatch"):
                self.check(definitions)
