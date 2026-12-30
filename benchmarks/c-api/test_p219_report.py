# SPDX-License-Identifier: LGPL-3.0-or-later
import struct
import unittest

import p219_report as report
from p219_sdks import apple_slices, needed_codecs, symbol_table


class RegressionChecks(unittest.TestCase):
    def test_rgb_benchmark_variance_does_not_hide_pixel_drift(self):
        rows = report.read(report.DOCS / "p21/rgb8.csv")
        rows[0]["original_median_ns"] = "1977.25"
        report.stable_rgb(rows, "linux-summary")
        for column, value in (("rgb_sha256", ""), ("rust_peak_kib", "nan"), ("cpus", "7")):
            with self.subTest(column=column), self.assertRaises(ValueError):
                report.stable_rgb([{**rows[0], column: value}, *rows[1:]], "linux-summary")
        with self.assertRaises(ValueError):
            report.stable_rgb(rows[1:], "linux-summary")

    def test_icc_tolerance_is_not_a_metadata_or_digest_exception(self):
        first = dict(profile="D1", result="checked", max_codes="1", lcms="2160")
        report.cross_arch("devices", [first], [dict(first, max_codes="2", lcms="2170")])
        with self.assertRaises(ValueError):
            report.cross_arch("devices", [first], [dict(first, result="missing-table")])
        with self.assertRaises(ValueError):
            report.cross_arch("colour", [dict(mdat="a", rgb_fnv64="1")], [dict(mdat="b", rgb_fnv64="2")])

    def test_registry_requires_distinct_modes_and_all_cleanups(self):
        rows = [
            dict(discovery=str(i), rounds="16", workers="8", init="32", cleanup="32", sessions="64")
            for i in (0, 1)
        ]
        report.validate("plugin_cycles", rows)
        for bad in [rows[0], dict(rows[1], cleanup="31")]:
            with self.assertRaises(ValueError):
                report.validate("plugin_cycles", [rows[0], bad])

    def test_defined_symbols_are_distinct_from_imports(self):
        nm = (
            "00000000 T _heif_init\n00000420 S _heif_error_success\n00000421 T heif_rs_bridge\n"
            "         U _heif_get_version\n         U aom_read\n00000440 T aom_read\n         U dav1d_open\n"
        )
        self.assertEqual(symbol_table(nm), {"heif_init": "FUNC", "heif_error_success": "OBJECT"})
        self.assertEqual(needed_codecs(nm), ["dav1d"])
        with self.assertRaises(ValueError):
            symbol_table(nm + "00000000 T heif_init\n")

    def test_simulator_archives_are_disjoint_and_bounded(self):
        for wide in [False, True]:

            def entry(cpu, at):
                if wide:
                    return struct.pack(">IIQQII", cpu, 0, at, 4, 2, 0)
                return struct.pack(">IIIII", cpu, 0, at, 4, 2)

            def universal(at):
                headers = (
                    struct.pack(">II", 0xCAFEBABE + wide, 2)
                    + entry(0x0100000C, 80)
                    + entry(0x01000007, at)
                )
                return headers.ljust(80, b"\0") + b"arm!x86!"

            self.assertEqual(apple_slices(universal(84)), {"arm64": b"arm!", "x86_64": b"x86!"})
            for at in [16, 80, 81, 88]:
                with self.assertRaises(ValueError):
                    apple_slices(universal(at))


if __name__ == "__main__":
    unittest.main()
