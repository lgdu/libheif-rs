# SPDX-License-Identifier: LGPL-3.0-or-later
"""Verify the P17 SDK package selection and application evidence offline."""
import csv
from itertools import product
from pathlib import Path
import unittest
from unittest.mock import patch

import p171_rebuild


ROOT = Path(__file__).resolve().parents[2] / "docs"


def records(name):
    with (ROOT / (name + ".csv")).open(newline="") as stream:
        return list(csv.DictReader(stream))


class DevelopmentPackages(unittest.TestCase):
    def test_installed_packages_use_host_architecture_and_exact_version(self):
        database = """libdav1d7:arm64 arm64 installed 1.4.1-1
libdav1d7:amd64 amd64 installed 1.4.1-2
libdav1d7:i386 i386 config-files 1.0.0
cmake-data all installed 3.28.3-1
git arm64 installed 1:2.56-1
build-essential arm64 not-installed
pkg-config:arm64 arm64 config-files 1.8.1"""
        with patch.object(p171_rebuild, "output", return_value=database):
            packages = p171_rebuild.installed("arm64")
            x86 = p171_rebuild.installed("amd64")
        self.assertEqual(packages["libdav1d7"], ("libdav1d7:arm64", "1.4.1-1"))
        self.assertEqual(packages["libdav1d7"], packages["libdav1d7:arm64"])
        self.assertEqual(packages["git"], ("git", "1:2.56-1"))
        self.assertEqual(x86["libdav1d7"], ("libdav1d7:amd64", "1.4.1-2"))
        self.assertEqual(packages["cmake-data"], x86["cmake-data"])
        self.assertEqual(set(packages), {"libdav1d7", "libdav1d7:arm64", "cmake-data", "git"})

    def test_both_sdks_match_the_stable_inventory(self):
        rows = records("p17/candidates")
        self.assertEqual(sorted(r["arch"] for r in rows), ["aarch64", "x86_64"])
        self.assertEqual(len({r["commit"] for r in rows}), 1)
        for r in rows:
            self.assertEqual((r["stable_exports"], r["checked_files"], r["resolved_dependencies"]),
                             ("466", "42", "9"))
            for key in ("library_sha256", "tar_sha256"):
                self.assertRegex(r[key], "^[0-9a-f]{64}$")

    def test_application_writes_match_with_one_documented_bitstream_change(self):
        def key(r):
            return (r["app"], r["format"])

        reference = {key(r): r for r in records("p16/apps-write")}
        rows = records("p17/sdk-write")
        self.assertEqual(sorted(map(key, rows)), sorted(product(("magick", "vips"), ("heic", "avif"))))
        tile, = (r for r in records("p16/tiles") if (r["provider"], r["mode"]) == ("sdk", "vips"))
        for row in rows:
            original = reference[key(row)]
            for field in ("bytes", "sha256"):
                self.assertEqual(row["upstream_" + field], original[field])
                expected = tile if key(row) == ("vips", "avif") else original
                self.assertEqual(row[field], expected[field])
            for field in ("magick_rgba8", "vips_raw"):
                self.assertEqual(row[field], original[field])
            self.assertEqual(row["same_file"], str(int(key(row) != ("vips", "avif"))))
