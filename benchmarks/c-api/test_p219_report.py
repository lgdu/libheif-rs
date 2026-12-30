# SPDX-License-Identifier: LGPL-3.0-or-later
from itertools import product
import struct
import unittest

import p219_report as report
from p219_sdks import apple_slices, encoder_sonames, needed_codecs, symbol_table


class RegressionChecks(unittest.TestCase):
    def test_late_encoder_names_must_match_the_embedded_sonames(self):
        text = (
            b"HEVC encoding: libx265.so.199 (on demand in libheif.so.1)\n"
            b"AV1 encoding: libaom.so.3 (on demand in libheif.so.1)\n"
        )
        data = b"libx265.so.199\0libaom.so.3\0"
        self.assertEqual(encoder_sonames(text, data), "libaom.so.3 libx265.so.199")
        for wrong in (text * 2, text.replace(b"AV1", b"HEVC"), text.replace(b"199", b"19")):
            with self.assertRaises(ValueError):
                encoder_sonames(wrong, data)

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

    def test_container_edits_need_fixed_packets_and_a_real_matrix_effect(self):
        rows = []
        for codec, writer, edit, item, matrix in product(
            ("heic", "avif"), ("rust", "libheif"), "01", "12", "19"
        ):
            i = int(item) - 1
            changed = i and edit == "1"
            rows.append(
                dict(
                    codec=codec,
                    writer=writer,
                    edit=edit,
                    item=item,
                    handle=f"9/13/{matrix}/1",
                    decoded="1/13/6/1",
                    ambient="45001/15635/16450" if changed else "0/0/0",
                    white="2030001" if changed else "0",
                    clli=f"{1000 + i}/{400 + i}",
                    mastering=f"{15635 + i}/{16450 + i}/{10000000 + i}/{50 + i}",
                    rgb_fnv64=matrix * 16,
                    mdat="c" * 64,
                )
            )
        report.validate("colour", rows)
        for key, value in [
            ("clli", "1001/401"),
            ("mdat", "b" * 64),
            ("mastering", "0/1/2/3"),
            ("white", "2030001"),
        ]:
            with self.assertRaises(ValueError):
                report.validate("colour", [dict(rows[0], **{key: value}), *rows[1:]])
        with self.assertRaises(ValueError):
            report.validate("colour", [dict(r, rgb_fnv64="a" * 16) for r in rows])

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
