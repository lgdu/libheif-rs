# SPDX-License-Identifier: LGPL-3.0-or-later
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import warnings
from zipfile import ZipFile

from p225_archives import desktop_rebuilds, locate, members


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

    def test_repeat_cannot_use_a_different_sdk_control_with_the_same_filenames(self):
        names = ("dist/libheif-rs-0.3.0-macos-arm64-sdk.tar.gz",
                 "dist/libheif-rs-0.3.0-windows-x86_64-gnu-sdk.tar.gz")
        with TemporaryDirectory() as directory:
            root = Path(directory)
            groups = {}
            for file in ("sdks", "sdk-control", "sdk-repeat"):
                mac, win = (hashlib.sha256((file + item).encode()).hexdigest() for item in names)
                groups[file] = dict(zip(names, (mac, win), strict=True))
                (root / f"{file}.csv").write_text(
                    "platform,arch,form,commit,package_sha256\n"
                    f"macos,arm64,shared,current,{mac}\nmacos,arm64,static,current,{mac}\n"
                    f"macos,arm64,framework,current,{mac}\n"
                    f"windows,x86_64,shared,current,{win}\nwindows,x86_64,static,current,{win}\n")
            packages = groups["sdks"]
            extra = {"desktop-control": groups["sdk-control"], "desktop-repeat": groups["sdk-repeat"]}
            desktop_rebuilds(extra, packages, root, "current")
            with self.assertRaisesRegex(ValueError, "desktop-sdk"):
                desktop_rebuilds(extra, packages, root, "wrong-revision")
            for group, values in {"desktop-sdk": packages, **extra}.items():
                with self.subTest(group=group), self.assertRaisesRegex(ValueError, group):
                    swapped = dict(zip(names, reversed(list(values.values())), strict=True))
                    if group == "desktop-sdk":
                        desktop_rebuilds(extra, swapped, root, "current")
                    else:
                        desktop_rebuilds({**extra, group: swapped}, packages, root, "current")
            extra["desktop-repeat"] = extra["desktop-control"]
            with self.assertRaisesRegex(ValueError, "desktop-repeat"):
                desktop_rebuilds(extra, packages, root, "current")
