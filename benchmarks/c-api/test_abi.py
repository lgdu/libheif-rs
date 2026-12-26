# SPDX-License-Identifier: LGPL-3.0-or-later
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from abi import native_elf


class NativeElf(unittest.TestCase):
    @patch('platform.system', return_value='Linux')
    def test_provider_must_match_host(self, _):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / 'library'
            for host, machine, other in [('x86_64', 62, 183), ('aarch64', 183, 62)]:
                with self.subTest(host=host), patch('platform.machine', return_value=host):
                    header = bytearray(64)
                    header[:7] = b'\x7fELF\x02\x01\x01'
                    header[16] = 3
                    header[18] = machine
                    path.write_bytes(header)
                    self.assertEqual(native_elf(path), host)
                    for offset, wrong in [(4, 1), (5, 2), (16, 2), (18, other)]:
                        invalid = header.copy()
                        invalid[offset] = wrong
                        path.write_bytes(invalid)
                        with self.assertRaises(ValueError):
                            native_elf(path)
                    path.write_bytes(header[:20])
                    with self.assertRaises(ValueError):
                        native_elf(path)
