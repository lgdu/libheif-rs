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
        self.assertEqual(entries["HDR 转 SDR"].implementation, "未实现")
        self.assertEqual(entries["AV1 配置"].verification, "局部验证")
        self.assertIn("4:2:0 仍拒绝 3", entries["AV1 配置"].gap)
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
        lossless, = [r for r in self.tables["api"] if r.name == "heif_encoder_set_lossless"]
        self.assertEqual(lossless.implementation, "未实现")
        self.assertIn("encode_lossless", lossless.gap)
        cases = {r.name: r for r in self.tables["test-cases"]}
        self.assertEqual(cases["HEVC ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["AVIF ispe odd size"].implementation, "部分移植")
        self.assertEqual(cases["x265 rejects oversized images"].verification, "局部验证")

    def test_native_rows_do_not_imply_general_conversion_or_c_abi_support(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name in ("单色", "4:2:2 采样", "4:4:4 采样"):
            self.assertEqual(entries[name].implementation, "部分实现")
            self.assertEqual(entries[name].verification, "局部验证")
            self.assertIn("编码", entries[name].gap)
        for name in ("HEIC 单色解码", "AVIF 单色解码", "HEIC 4:2:2 解码",
                     "AVIF 4:2:2 解码", "原生平面只读访问"):
            self.assertEqual(entries[name].implementation, "已实现")
            self.assertEqual(entries[name].verification, "已验证")
            self.assertIn("benchmarks/libheif/test_p6.py", entries[name].evidence)
            self.assertIn("docs/p6-planes.zh-CN.md", entries[name].evidence)
        api = {r.name: r for r in self.tables["api"]}
        self.assertNotEqual(api["heif_image_get_plane_readonly2"].verification, "已验证")

    def test_fifth_batch_native_encoding_and_heic_444_decode(self):
        evidence = "docs/p6-native.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        for codec in ("HEIC", "AVIF"):
            for feature in ("单色编码", "4:2:2 编码", "4:4:4 编码"):
                row = entries[f"{codec} {feature}"]
                self.assertEqual((row.implementation, row.verification), ("已实现", "已验证"))
                for term in ("8/10 位", "全范围 NCLX 1/13/6", "Q80", "无损"):
                    self.assertIn(term, row.detail)
                self.assertIn(evidence, row.evidence)
                self.assertIn("benchmarks/libheif/test_encode_formats.py", row.evidence)
                self.assertIn(f"crates/heif-{codec.lower()}/tests/encode.rs", row.evidence)
        row = entries["HEIC 4:4:4 解码"]
        for output in ("RGB8", "原生平面", "借用"):
            self.assertIn(output, row.detail)
        self.assertIn("benchmarks/libheif/test_p6.py", row.evidence)
        self.assertIn(evidence, row.evidence)
        self.assertIn("check_heic444.py", entries["编码质量"].evidence)
        for quality in ("Q0", "Q10"):
            self.assertIn(quality, entries["HEIC 4:4:4 编码"].gap)

        params = {(r.group, r.name): r for r in self.tables["config"]}
        backends = {(r.kind, r.name): r for r in self.tables["codecs"]}
        self.assertEqual(backends["解码", "libaom"].implementation, "未实现")
        self.assertIn(evidence, backends["解码", "libde265"].evidence)
        for backend, plugin in (("libaom", "aom"), ("x265", "x265")):
            for row in (backends["编码", backend], params[plugin, "chroma"], params[plugin, "lossless"]):
                self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
                self.assertIn(evidence, row.evidence)
                for layout in ("单色", "4:2:0", "4:2:2", "4:4:4"):
                    self.assertIn(layout, row.gap)
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_context_encode_image", "heif_encoder_set_lossy_quality", "heif_encoder_set_lossless"):
            self.assertEqual((api[name].implementation, api[name].verification), ("未实现", "未验证"))
            self.assertIn("4:4:4", api[name].gap)

    def test_sixth_batch_buffers_are_scoped_rust_interfaces(self):
        evidence = "docs/p6-buffers.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        for name, test, method in (
            ("HEIC 原地平面编码", "heic/tests/encode.rs", "encode_planar_in_place"),
            ("HEIC 解码到复用连续平面", "heic/tests/decode.rs", "decode_planar_into"),
            ("AVIF 解码到复用连续平面", "avif/tests/decode.rs", "decode_planar_into"),
        ):
            row = entries[name]
            self.assertEqual((row.implementation, row.verification), ("已实现", "已验证"))
            depths = "8/10/12 位"
            for term in (depths, "单色", "4:2:0", "4:2:2", "4:4:4"):
                self.assertIn(term, row.detail)
            self.assertIn(method, row.gap)
            for path in (evidence, "benchmarks/libheif/test_buffers.py", "crates/heif-" + test):
                self.assertIn(path, row.evidence.split())
        self.assertNotIn("AVIF 原地平面编码", entries)
        self.assertIn("保留容量", entries["HEIC 原地平面编码"].gap)
        for name in ("图像和平面", "平面输出", "通用上下文", "资源限制"):
            self.assertEqual(entries[name].implementation, "部分实现")
            self.assertIn(evidence, entries[name].evidence)
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_image_create", "heif_image_add_plane_safe", "heif_image_get_plane2",
                     "heif_decode_image", "heif_context_encode_image", "heif_image_extend_padding_to_size"):
            self.assertEqual((api[name].implementation, api[name].verification), ("未实现", "未验证"))
            self.assertIn(evidence, api[name].evidence)
        self.assertIn("通用 C 分配器", api["heif_image_add_plane_safe"].gap)
        self.assertIn("decode_planar_into", api["heif_decode_image"].gap)
        self.assertIn("encode_planar_in_place", api["heif_context_encode_image"].gap)

    def test_12bit_decode_and_encode_scope(self):
        evidence = "docs/p6-12bit.zh-CN.md"
        entries = {r.name: r for r in self.tables["features"]}
        backends = {(r.kind, r.name): r for r in self.tables["codecs"]}
        for codec, decoder, encoder in (("HEIC", "libde265", "x265"), ("AVIF", "dav1d", "libaom")):
            decoded = entries[f"{codec} 12 位解码"]
            self.assertEqual((decoded.implementation, decoded.verification), ("已实现", "已验证"))
            for term in ("单色", "4:2:0", "4:2:2", "4:4:4", "全范围 1/13/6", "有限范围 1/1/1"):
                self.assertIn(term, decoded.detail)
            for output in ("RGB8", "独立连续平面", "复用输出", "借用行", "全部 12 位"):
                self.assertIn(output, decoded.gap)
            for path in (evidence, "benchmarks/libheif/test_p6.py", f"crates/heif-{codec.lower()}/tests/decode.rs"):
                self.assertIn(path, decoded.evidence.split())
            self.assertIn(evidence, entries[f"{codec} 解码到复用连续平面"].evidence)
            self.assertIn("8/10/12 位", backends["解码", decoder].gap)
            self.assertIn(evidence, backends["解码", decoder].evidence)
            encoded = entries[f"{codec} 12 位编码"]
            self.assertEqual((encoded.implementation, encoded.verification), ("已实现", "已验证"))
            for term in ("单色", "4:2:0", "4:2:2", "4:4:4", "Q80", "无损", "全范围 NCLX 1/13/6"):
                self.assertIn(term, encoded.detail)
            self.assertIn("docs/p6-encode12-wide.zh-CN.md", encoded.evidence)
            self.assertIn("benchmarks/libheif/test_encode_formats.py", encoded.evidence)
            self.assertIn(f"crates/heif-{codec.lower()}/tests/encode.rs", encoded.evidence)
            self.assertIn("8/10/12 位", backends["编码", encoder].gap)
        aggregate = entries["其他高位深路径"]
        self.assertEqual((aggregate.implementation, aggregate.verification), ("已实现", "已验证"))
        self.assertIn("12 位编码", aggregate.gap)
        self.assertIn("本机字节序", entries["原生平面只读访问"].gap)
        self.assertIn("Profile 2", entries["AV1 配置"].gap)
        self.assertIn("tools/compatibility/probe.py", entries["AVIF 12 位解码"].evidence)
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_decode_image", "heif_image_get_bits_per_pixel_range", "heif_image_get_plane_readonly2",
                     "heif_image_get_plane2", "heif_context_encode_image"):
            self.assertEqual((api[name].implementation, api[name].verification), ("未实现", "未验证"))
            self.assertIn("12 位", api[name].gap)
            self.assertIn(evidence, api[name].evidence)

    def test_alpha_benchmarks_cover_only_the_measured_rust_paths(self):
        report = "docs/alpha-full.zh-CN.md"
        owned_test = "tools/compatibility/owned_alpha.rs"
        rows = [r for r in self.tables["codecs"] if report in r.evidence.split()]
        self.assertEqual({(r.kind, r.name) for r in rows},
                         {("编码", "x265"), ("编码", "libaom"), ("解码", "libde265"), ("解码", "dav1d")})
        for row in rows:
            self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
            self.assertEqual(owned_test in row.evidence.split(), row.kind == "解码")
        features = {r.name: r for r in self.tables["features"]}
        for name in ("编码质量", "无损编码", "图像和平面", "平面输出", "原生平面只读访问", "Alpha 通道"):
            self.assertIn(report, features[name].evidence.split())
        self.assertIn(owned_test, features["平面输出"].evidence.split())
        self.assertNotIn(report, features["预乘 Alpha"].evidence.split())
        self.assertEqual(features["Alpha 通道"].verification, "局部验证")
        api = {r.name: r for r in self.tables["api"]}
        for name in ("heif_decode_image", "heif_context_encode_image"):
            self.assertIn(report, api[name].evidence.split())
            self.assertEqual((api[name].implementation, api[name].verification), ("未实现", "未验证"))

    def test_alpha_support_stays_scoped_to_static_images_and_rust_entry_points(self):
        entries = {r.name: r for r in self.tables["features"]}
        self.assertEqual(len(self.tables["features"]), 139)
        self.assertIn("不透明主图", entries["宽通道与字节序"].detail)
        self.assertIn("decode_wide_rgba", entries["宽通道与字节序"].gap)
        self.assertIn("with_decoded_alpha_planes", entries["原生平面只读访问"].gap)
        self.assertIn("decode_planar_with_alpha_into", entries["图像和平面"].gap)
        for term in ("同尺寸", "同编码", "同位深", "8/10/12 位", "114 组", "96 组", "18 组", "多辅助图"):
            self.assertIn(term, entries["Alpha 通道"].gap)
        params = {(r.group, r.name): r for r in self.tables["config"]}
        for name in ("alpha-quality", "lossless-alpha"):
            item = params["aom", name]
            self.assertEqual((item.implementation, item.verification, item.phase), ("部分实现", "局部验证", "P7"))
            self.assertIn("AlphaOptions.alpha", item.gap)
            self.assertNotIn(("x265", name), params)
        for key in (("aom", "alpha-min-q"), ("aom", "alpha-max-q"),
                    ("heif_color_conversion_options_ext", "alpha_composition_mode"),
                    ("heif_sequence_encoding_options", "save_alpha_channel")):
            self.assertEqual((params[key].implementation, params[key].verification), ("未实现", "未验证"))
        self.assertEqual(params["aom", "aom:*"].phase, "P6")
        self.assertIn("Rust 扩展", params["x265", "quality"].gap)
        save = params["heif_encoding_options", "save_alpha_channel"]
        self.assertEqual((save.implementation, save.verification), ("部分实现", "局部验证"))
        api = {r.name: r for r in self.tables["api"]}
        for name, term in (("heif_decode_image", "decode_planar_with_alpha_into"),
                           ("heif_context_encode_image", "encode_planar_with_alpha"),
                           ("heif_image_handle_has_alpha_channel", "单色 Alpha")):
            self.assertEqual((api[name].implementation, api[name].verification), ("未实现", "未验证"))
            self.assertIn(term, api[name].gap)
        for item in (entries["Alpha 通道"], entries["预乘 Alpha"], params["aom", "alpha-quality"],
                     params["aom", "lossless-alpha"], save, api["heif_decode_image"], api["heif_context_encode_image"]):
            for path in ("tools/compatibility/alpha.rs", "tools/compatibility/alpha.c", "docs/p7-alpha.zh-CN.md"):
                self.assertIn(path, item.evidence.split())

    def test_pixels_and_collections_have_scoped_reference_checks(self):
        entries = {r.name: r for r in self.tables["features"]}
        for name, path in (("宽通道与字节序", "benchmarks/libheif/check_wide.py"),
                           ("像素宽高比", "crates/heif-core/tests/items.rs")):
            self.assertEqual((entries[name].implementation, entries[name].verification),
                             ("已实现", "已验证"))
            self.assertIn(path, entries[name].evidence)
        for name in ("Alpha 通道", "预乘 Alpha", "缩略图", "多图与主图选择", "通用 item"):
            self.assertEqual((entries[name].implementation, entries[name].verification),
                             ("部分实现", "局部验证"))
            self.assertIn("tools/compatibility/multi_image.rs", entries[name].evidence)
        collection = entries["多图与主图选择"]
        for term in ("mux_collection", "mux_images", "1–1000", "100 个去重属性", "256 MiB"):
            self.assertIn(term, collection.gap)
        self.assertIn("docs/p7-collections.zh-CN.md", collection.evidence)
        limits = {r.name: r for r in self.tables["config"] if r.group == "heif_security_limits"}
        for key in ("max_items", "max_children_per_box"):
            self.assertEqual(limits[key].implementation, "部分实现")
            self.assertEqual(limits[key].verification, "局部验证")
            self.assertIn("crates/heif-core/tests/pair/collection.rs", limits[key].evidence)
        self.assertIn("ipco 限 100 个属性", limits["max_children_per_box"].gap)
        self.assertIn("encode_with_thumbnail", entries["缩略图"].gap)
        cases = {r.origin: r for r in self.tables["test-cases"]}
        for module, lines in (("conversion", (777, 827, 874, 942)), ("scale_plane_checks", (97,)),
                              ("extract_area_plane_checks", (62, 92))):
            for line in lines:
                case = cases[f"tests/{module}.cc#L{line}"]
                self.assertEqual((case.implementation, case.verification), ("已移植", "已验证"))
                self.assertIn("crates/heif-pixels/tests/", case.evidence)
        for module, line in (("scale_plane_checks", 82), ("extract_area_plane_checks", 47)):
            case = cases[f"tests/{module}.cc#L{line}"]
            self.assertEqual((case.implementation, case.verification), ("部分移植", "局部验证"))

    def test_relationships_and_mixed_layouts_have_bounded_rust_evidence(self):
        features = {row.name: row for row in self.tables["features"]}
        report = "docs/p7-relationships.zh-CN.md"
        for name, terms in {
            "多图与主图选择": ("同编码", "混排", "72 个文件", "240 个图像项", "pitm", "ftyp"),
            "图像引用": ("from_file", "改绑", "解绑", "thmb", "auxl", "prem", "多目标"),
            "通用 item": ("append", "replace", "保留 ID"),
            "缩略图": ("set_thumbnail", "多张缩略图", "宽高"),
            "任意辅助图": ("auxiliary_type", "alpha_image_id", "depth_image_id", "other_auxiliary_images"),
            "深度图": ("depth_image_id", "decode_depth", "set_depth", "缺深度表示信息"),
            "Alpha 通道": ("decode_item_rgba", "decode_item_planar_with_alpha", "decode_item_wide_rgba"),
            "自定义属性": ("非必要扩展", "UUID", "拒绝未知必要属性", "缺通用原始属性读写接口"),
        }.items():
            with self.subTest(feature=name):
                row = features[name]
                self.assertEqual((row.implementation, row.verification), ("部分实现", "局部验证"))
                self.assertIn(report, row.evidence.split())
                for term in terms:
                    self.assertIn(term, row.gap)
        for name in ("图像引用", "自定义属性"):
            self.assertIn("crates/heif-core/tests/pair/relationships.rs", features[name].evidence.split())
            self.assertIn("crates/heif-core/src/pair/collection/import.rs", features[name].evidence.split())
        for name in ("深度图", "任意辅助图", "缩略图", "Alpha 通道"):
            for ext in ("rs", "c"):
                self.assertIn("tools/compatibility/multi_image." + ext, features[name].evidence.split())
        params = {(r.group, r.name): r for r in self.tables["config"]}
        self.assertIn("1000 条单目标引用", params["heif_security_limits", "max_children_per_box"].gap)
        self.assertIn("固定单线程", params["heif_decoding_options", "num_codec_threads"].gap)
        self.assertIn("混排", params["heif_encoding_options", "output_nclx_profile"].gap)
        for codec in ("libde265", "dav1d"):
            row, = [r for r in self.tables["codecs"] if r.kind == "解码" and r.name == codec]
            self.assertIn("decode_depth", row.gap)
            self.assertIn(report, row.evidence.split())

    def test_relationship_analogues_do_not_claim_c_or_depth_metadata_support(self):
        api = {r.name: r for r in self.tables["api"]}
        for name, term in {
            "context_add_item": "append",
            "context_add_item_reference": "set_depth",
            "context_add_item_references": "多目标",
            "context_assign_thumbnail": "set_thumbnail",
            "context_set_primary_image": "ftyp",
            "context_get_image_handle": "decode_item_wide_rgba",
            "context_write": "ImageCollection::write",
            "image_handle_has_depth_image": "depth_image_id",
            "image_handle_get_number_of_depth_images": "至多一张",
            "image_handle_get_list_of_depth_image_IDs": "depth_image_id",
            "image_handle_get_depth_image_handle": "decode_depth",
            "image_handle_get_list_of_auxiliary_image_IDs": "other_auxiliary_images",
            "image_handle_get_auxiliary_type": "auxiliary_type",
            "item_add_raw_property": "未公开通用原始属性读写接口",
        }.items():
            with self.subTest(symbol=name):
                row = api["heif_" + name]
                self.assertEqual((row.implementation, row.verification), ("未实现", "未验证"))
                self.assertIn(term, row.gap)
                self.assertIn("docs/p7-relationships.zh-CN.md", row.evidence.split())
        for name in ("heif_image_handle_get_depth_image_representation_info", "heif_depth_representation_info_free"):
            row = api[name]
            self.assertEqual((row.implementation, row.verification, row.evidence), ("未实现", "未验证", ""))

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
        overview = docs[DEST.parent / "compatibility.zh-CN.md"]
        for term in ("p6-native.zh-CN.md", "Q0", "Q10", "FFmpeg", "libde265",
                     "p6-buffers.zh-CN.md", "caller_buffer_bytes", "buffer_setup_ns",
                     "planar_input_capacity", "PlanarInfo::required_bytes",
                     "p6-12bit.zh-CN.md", "with_decoded_planes", "低 12 位", "12 位编码",
                     "[P7 第四批](p7-relationships.zh-CN.md)", "多辅助图过滤"):
            self.assertIn(term, overview)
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
