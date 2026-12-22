# SPDX-License-Identifier: LGPL-3.0-or-later
"""Regression checks for the release-specific inventory and review rules."""
import csv
from dataclasses import astuple, replace
import json
from pathlib import Path
import tempfile
import unittest

from catalog import COLUMNS, DEST, ROOT, VERSION, source_files
from matrix import HERE, apply_status, assemble, outputs, render_html, validate


class MatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = source_files(ROOT / f"target/libheif-bench/libheif-{VERSION}.tar.gz")
        cls.tables = assemble(cls.data)
        apply_status(cls.tables, HERE / "status.tsv")

    def test_untrusted_archive_is_rejected_before_parsing(self):
        with self.assertRaisesRegex(ValueError, "checksum"):
            source_files(HERE / "status.tsv")

    def test_abi_and_adjacent_rust_paths_remain_distinct(self):
        items = {r.name: r for r in self.tables["api"]}
        self.assertEqual(items["heif_error_success"].kind, "C 数据")
        self.assertEqual(items["heif_context_add_tiled_image"].kind, "实验函数")
        self.assertEqual(items["heif_property_camera_intrinsic_matrix_alloc"].kind, "扩展声明")
        self.assertEqual(items["heif_error_ok"].kind, "扩展声明")
        self.assertIn("heif-heic", items["heif_decode_image"].evidence)
        cpp = [r for r in self.tables["cpp"] if r.group == "Image" and r.name.startswith("get_plane(")]
        self.assertEqual(len(cpp), 2)
        self.assertEqual(sum(r.name.endswith(" const") for r in cpp), 1)

    def test_configuration_conditions_and_defaults(self):
        entries = {(r.group, r.name): r for r in self.tables["config"]}
        self.assertIn("默认 ON", entries["CMakeLists.txt", "WITH_DAV1D_PLUGIN"].detail)
        self.assertIn("默认 1000", entries["heif_security_limits", "max_number_of_file_brands"].detail)
        self.assertIn("默认 0", entries["heif_decoding_options", "num_codec_threads"].detail)
        self.assertIn("minimum=0", entries["aom", "quality"].detail)
        self.assertIn("maximum=100", entries["aom", "quality"].detail)
        self.assertNotIn(("rav1e", "quality"), entries)  # Registration is commented out.
        self.assertEqual(entries["svt", "chroma"].verification, "上游停用")
        self.assertIn("OPENJPH", entries["openjph", "tilepart_division"].detail)

    def test_conditional_cases_and_parameterized_branches(self):
        cases = self.tables["test-cases"]
        self.assertEqual({r.name for r in cases if r.verification == "上游停用"},
                         {"Create images", "Encode HDR"})
        self.assertTrue(any("Brotli_FOUND" in r.detail and "NOT (WITH_REDUCED_VISIBILITY)" in r.detail
                            for r in cases))
        details = self.tables["test-details"]
        self.assertEqual(sum(r.kind == "GENERATE" for r in details), 63)
        self.assertTrue(any("from_range(GetAllColorStates(GetUnsupportedMatrices()))" in r.name
                            for r in details))

    def test_heic_scope_is_independent_from_abi_and_full_port(self):
        entries = {r.name: r for r in self.tables["features"]}
        self.assertEqual(entries["HEIC 编码"].verification, "已验证")
        self.assertIn("64", entries["HEIC 编码"].detail)
        for name in ("HEIC 小图编码", "AVIF 10 位解码", "AVIF 4:4:4 解码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6.zh-CN.md", entries[name].evidence)
        for name in ("HEIC 10 位解码", "AVIF 10 位 4:4:4 解码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6-depth.zh-CN.md", entries[name].evidence)
        for name in ("其他高位深路径", "其他 4:4:4 路径", "HDR 转 SDR"):
            self.assertEqual(entries[name].implementation, "未实现")
        self.assertEqual(entries["AV1 配置"].verification, "差异复现")
        self.assertIn("保留值 3", entries["AV1 配置"].gap)
        self.assertIn("199", entries["HEIC 小图编码"].detail)
        self.assertEqual(entries["平面输出"].implementation, "部分实现")
        backend, = [r for r in self.tables["codecs"] if r.name == "x265"]
        self.assertEqual(backend.implementation, "部分实现")
        options = {r.name: r for r in self.tables["config"] if r.group == "x265"}
        self.assertIn("medium", options["preset"].gap)
        self.assertEqual(entries["无损编码"].implementation, "部分实现")
        for name in ("HEIC 4:4:4 解码", "HEIC 10 位编码", "AVIF 10 位编码",
                     "HEIC RGB8 无损编码", "AVIF RGB8 无损编码",
                     "HEIC 4:2:0 无损编码", "AVIF 4:2:0 无损编码"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("docs/p6-encode.zh-CN.md", entries[name].evidence)
        params = {(r.group, r.name): r for r in self.tables["config"]}
        for codec in ("aom", "x265"):
            for name in ("chroma", "lossless"):
                self.assertEqual(params[codec, name].implementation, "部分实现")
                self.assertEqual(params[codec, name].verification, "局部验证")
        self.assertEqual(params["aom", "lossless-alpha"].implementation, "未实现")
        lossless, = [r for r in self.tables["api"] if r.name == "heif_encoder_set_lossless"]
        self.assertEqual(lossless.implementation, "未实现")
        self.assertIn("encode_lossless", lossless.gap)
        cases = {r.name: r for r in self.tables["test-cases"]}
        self.assertEqual(cases["HEVC ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["AVIF ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["x265 rejects oversized images"].verification, "局部验证")

    def test_native_rows_do_not_imply_encoder_or_c_abi_support(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name in ("单色", "4:2:2 采样"):
            self.assertEqual(entries[name].implementation, "部分实现")
            self.assertIn("编码", entries[name].gap)
        for name in ("HEIC 单色解码", "AVIF 单色解码", "HEIC 4:2:2 解码",
                     "AVIF 4:2:2 解码", "原生平面只读访问"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("benchmarks/libheif/test_p6.py", entries[name].evidence)
            self.assertIn("docs/p6-planes.zh-CN.md", entries[name].evidence)
        api = {r.name: r for r in self.tables["api"]}
        self.assertNotEqual(api["heif_image_get_plane_readonly2"].verification, "已验证")

    def test_review_keys_and_evidence_are_checked(self):
        tables = {k: list(rows) for k, rows in self.tables.items()}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "statuses.tsv"
            path.write_text("api\tC 函数\tmissing\tstale\tunknown#L1\n")
            with self.assertRaisesRegex(ValueError, "Unknown"):
                apply_status(tables, path)
        tables["features"][0] = replace(tables["features"][0], evidence="", verification="已验证",
                                        implementation="已实现")
        with self.assertRaisesRegex(ValueError, "Missing evidence"):
            validate(tables, self.data)

    def test_csv_and_searchable_report_round_trip(self):
        docs = outputs(self.tables)
        for table, rows in self.tables.items():
            values = list(csv.reader(docs[DEST / f"{table}.csv"].splitlines()))
            self.assertEqual(values[0], COLUMNS)
            self.assertEqual(values[1:], [list(astuple(r)) for r in rows])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "matrix.html"
            render_html(self.tables, path)
            script = path.read_text().split("const data = ", 1)[1].split(";\n", 1)[0]
            embedded = json.loads(script)
            self.assertEqual(list(self.tables), list(embedded["rows"]))
            self.assertNotIn("<", script)
