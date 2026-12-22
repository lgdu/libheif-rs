# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read CTest registrations and individual tests without running any fixtures."""
import re

from catalog import Row, loc
from configuration import cpp_guards, strip_comments

# Similar tests only. They neither port nor execute the upstream assertions.
RELATED = {
    "clap_decode": "crates/heif-heic/tests/decode.rs",
    "clap_zero_size": "crates/heif-heic/src/aperture.rs",
    "hevc_sps": "crates/heif-heic/src/hevc.rs",
    "nal_split": "crates/heif-heic/tests/decode.rs",
    "coded_picture_count": "crates/heif-heic/tests/decode.rs",
    "idat": "crates/heif-core/tests/items.rs",
    "conversion": "crates/heif-pixels/src/color.rs crates/heif-pixels/src/i420.rs",
}


# Search hints group upstream targets by behavior, independently of test results.
TOPICS = {
    "图像和平面": "add_channel_checks fill_channel plane_layout encode_plane_layout",
    "Alpha 通道": "alpha_composite_decode alpha_cycle_deadlock duplicate_alpha_channel",
    "AV1 配置": "av1_coded_size",
    "AVC": "avc_box",
    "box 边界与位流": "bitstream_tests box_equals extended_type fraction zero_length_memcpy",
    "诊断输出": "box_dump_limit",
    "HEIC 裁剪与尺寸限制": "clap_decode clap_zero_size",
    "HEVC 配置": "hevc_sps nal_split coded_picture_count",
    "多分量图像": "component_descriptions pixel_data_types",
    "色度转换选项": "conversion conversion_operator_contract",
    "区域和填充": "crop_plane_checks extend_to_size_checks extract_area_plane_checks",
    "C++ 包装": "cxx_wrapper",
    "图像尺寸与位深": "decoded_bit_depth_mismatch",
    "压缩元数据": "decompression_bomb",
    "图块并发": "derived_images_shared_input_threads parallel_grid_deadlock",
    "静态图编码": "encode encode_handle_queries",
    "网格编码": "encode_grid",
    "HEIC 编码": "encode_hevc_bitdepth hevc_brands",
    "HTJ2K": "encode_htj2k",
    "JPEG 2000": "encode_jpeg2000 jpeg2000 jpeg2000_openjpeg_grid_limit jpeg2000_signed_components",
    "实体组": "entity_groups",
    "错误与警告": "error_item_decode exception_guard",
    "Exif": "exif_ifd_loop",
    "替代后端": "ffmpeg_decode_bitdepth",
    "主图索引": "file_layout",
    "网格解码": "grid_tile_missing",
    "统一 ID": "id_creator",
    "主图数据区间": "idat",
    "身份派生图": "iden_declared_size",
    "元数据块": "image_description_metadata",
    "资源限制": "inband_coded_size_limit",
    "属性关联": "item_properties",
    "通用 item": "item_writing",
    "JPEG": "jpeg_coded_size",
    "紧凑 mini 格式": "mini_box mini_decode mini_security_limits",
    "OMAF": "omaf omaf_boxes",
    "叠加图": "overlay_amplification overlay_offsets overlay_spec_parse pixelimage_overlay",
    "随附工具与集成": "pngdecode tiffdecode",
    "NCLX 读取与 ICC 配置": "read_color_profile_properties",
    "区域几何和蒙版": "region",
    "旋转": "rotate_planes",
    "缩放": "scale_plane_checks",
    "轨道和时基": "sdtp_sample_limit",
    "TAI": "tai",
    "文本": "text text_internal",
    "独立图块": "tiling_combined_images",
    "轨道引用": "track_reference_duplicates",
    "方向写入与变换顺序": "transformation_amplification",
    "VVC": "vvc_sps",
    "文件及回调输出": "write_to_file",
}
TARGET_TOPIC = {name: topic for topic, names in TOPICS.items() for name in names.split()}


def topic(name):
    if name.startswith("uncompressed_"):
        return "非压缩图像"
    if name.startswith("sequence_"):
        return "序列与轨道"
    return TARGET_TOPIC[name]


def phase(name):
    if name in ("encode", "encode_hevc_bitdepth", "hevc_brands"):
        return "P5"
    for stage, prefix in [
        ("P7", "alpha duplicate_alpha entity_groups idat file_layout item_writing id_creator mini box_equals extended_type"),
        ("P8", "grid encode_grid clap overlay tiling transfor rotate parallel_grid iden derived pixelimage_overlay"),
        ("P9", "read_color exif image_description item_properties decompression_bomb"),
        ("P10", "sequence sdtp track_reference omaf region tai text"),
        ("P11", "uncompressed vvc jpeg encode_jpeg encode_htj avc ffmpeg component_descriptions pixel_data_types"),
        ("P12", "cxx exception write_to_file error_item box_dump_limit"),
        ("P13", "tiff png"),
    ]:
        if name.startswith(tuple(prefix.split())):
            return stage
    return "P6"


def registrations(data):
    file = "tests/CMakeLists.txt"
    stack = ["BUILD_TESTING"]
    for i, line in enumerate(data[file].splitlines(), 1):
        m = re.match(r'\s*(if|else|endif|add_libheif_test|add_heifio_test)\s*\((.*?)\)', line)
        if not m:
            continue
        op, value = m.groups()
        if op == "if":
            stack.append(value)
        elif op == "else":
            stack[-1] = "NOT (" + stack[-1] + ")"
        elif op == "endif":
            stack.pop()
        else:
            yield Row("CTest", op.split("_")[1], value, " AND ".join(stack),
                      "未移植", "未在 Rust 运行", f"{topic(value)} · tests/{value}.cc", "",
                      phase(value), loc(file, i))
    if len(stack) != 1:
        raise ValueError("Unbalanced CMake test conditions")


def closing(text, start, left, right):
    depth = 0
    for m in re.finditer(r'"(?:\\.|[^"\\])*"|[(){}]', text[start:]):
        depth += (m[0] == left) - (m[0] == right)
        if depth == 0:
            return start + m.end()
    raise ValueError("Unbalanced test expression")


def inventory(data, tables):
    targets = {r.name: r for r in registrations(data)}
    tables["test-targets"].extend(targets.values())
    sources = {f[6:-3] for f, s in data.items() if f.startswith("tests/") and
               f.endswith(".cc") and re.search(r'\bTEST_CASE\s*\(', s)}
    if targets.keys() != sources:
        raise ValueError(f"Unmatched test files {targets.keys() ^ sources}")
    for name, target in targets.items():
        file = f"tests/{name}.cc"
        body = strip_comments(data[file])
        guards = dict(cpp_guards(body))
        case_end, title = 0, ""
        for m in re.finditer(r'\b(TEST_CASE|DYNAMIC_SECTION|SECTION|GENERATE)\s*\(', body):
            kind = m[1]
            end = closing(body, m.end() - 1, "(", ")")
            args = " ".join(body[m.end():end-1].split())
            line = body.count("\n", 0, m.start()) + 1
            guard = " && ".join(guards[line])
            condition = target.detail + (" / #if " + guard if guard else "")
            status = "上游停用" if "0" in guards[line] else "未在 Rust 运行"
            stage = phase(name)
            if kind == "TEST_CASE":
                case_end = closing(body, body.index("{", end), "{", "}")
                title, tags = re.fullmatch(r'"((?:\\.|[^"\\])*)"(.*)', args).groups()
                tags = tags.lstrip(", ").strip('"')
                condition = topic(name) + " / " + condition
                if tags:
                    condition += " " + tags
                if re.search(r'\bSKIP\s*\(', body[end:case_end]):
                    condition += " / 含 SKIP"
                related = RELATED.get(name, "")
                if name == "hevc_brands":
                    if "sequence" in title:
                        stage = "P10"
                    elif "grid" in title:
                        stage = "P8"
                if name == "inband_coded_size_limit" and title.startswith(("avc:", "jpeg:")):
                    stage = "P11"
                if name == "encode" and "thumbnail" in title:
                    stage = "P7"
                if name == "encode" and "kvazaar" in title:
                    stage = "P11"
                gap = "有相关 Rust 测试，需对齐断言" if related else "待映射原始断言"
                if status == "上游停用":
                    gap = "记录停用声明，单独评审"
                tables["test-cases"].append(Row("Catch2", name, title, condition, "未移植",
                                                status, gap, related, stage, loc(file, line)))
            else:
                parent = title if m.start() < case_end else "共享辅助函数"
                tables["test-details"].append(Row(kind, name, args, parent + " / " + condition,
                                                  "未移植", status, "按原用例核对分支和数据组合",
                                                  "", stage, loc(file, line)))
    file = "examples/test_c_api.c"
    line = data[file].count("\n", 0, data[file].index("int main()")) + 1
    tables["test-bindings"].append(Row("C 编译", file, "main", "用 C 编译公开头文件",
                                       "未移植", "未在 Rust 运行", "缺少兼容头文件", "", "P12", loc(file, line)))
    for file, pattern in [("go/heif/heif_test.go", r"func (Test\w+)\("),
                          ("tests/test-race.go", r"func (main)\("),
                          ("scripts/test-javascript.js", r"assert\((.+)\)")]:
        for i, line in enumerate(data[file].splitlines(), 1):
            m = re.match(pattern, line)
            if m:
                kind = "JS 断言" if file.endswith(".js") else "Go 测试"
                tables["test-bindings"].append(Row(kind, file, m[1], line.strip(), "未移植",
                                                   "未在 Rust 运行", "绑定尚未兼容", "", "P12", loc(file, i)))
