# SPDX-License-Identifier: LGPL-3.0-or-later
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import warnings
from zipfile import ZipFile

from p225_archives import locate, members


class ArchiveChecks(unittest.TestCase):
    def test_outer_zip_has_to_match_the_run_and_digest(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            folder = root / "22"
            folder.mkdir()
            path = folder / "bundle-24.04.zip"
            path.write_bytes(b"test")
            row = dict(
                run_id="22",
                artifact="bundle-24.04",
                bytes="4",
                sha256=hashlib.sha256(b"test").hexdigest(),
            )
            self.assertEqual(locate([root], row), path)
            for changed in (dict(artifact="../22/bundle"), dict(run_id="23"), dict(bytes="5")):
                with self.assertRaises(ValueError):
                    locate([root], {**row, **changed})
            path.write_bytes(b"copy")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                locate([root], row)

    def test_rebuild_order_is_irrelevant_but_contents_and_duplicates_matter(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "build.zip"

            def pack(pairs):
                with ZipFile(path, "w") as out:
                    for name, data in pairs:
                        out.writestr(name, data)
                return members(path)

            entries = [("dir/sdk.tar.gz", b"one"), ("lock", b"two")]
            self.assertEqual(pack(entries), pack(reversed(entries)))
            self.assertNotEqual(pack(entries), pack([entries[0], ("lock", b"new")]))
            with warnings.catch_warnings():
                warnings.filterwarnings("ignore", message="Duplicate name:")
                with self.assertRaisesRegex(ValueError, "repeated member"):
                    pack(entries + entries)
