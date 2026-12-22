# SPDX-License-Identifier: LGPL-3.0-or-later
"""Shared inventory format and source anchors. Only read a verified release."""
from dataclasses import dataclass
from pathlib import Path
import hashlib
import re
import tarfile

ROOT = Path(__file__).resolve().parents[2]
DEST = ROOT / "docs/compatibility"
VERSION = "1.23.7"
DIGEST = "f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475"
UPSTREAM = "https://github.com/strukturag/libheif/blob/v" + VERSION
API = "libheif/api/libheif/"
COLUMNS = ["类别", "模块", "条目", "上游声明或范围", "实现状态", "验证状态", "Rust 对应或差距", "本仓库证据", "计划", "上游位置"]


@dataclass(frozen=True)
class Row:
    kind: str
    group: str
    name: str
    detail: str
    implementation: str
    verification: str
    gap: str
    evidence: str
    phase: str
    origin: str


def source_files(archive):
    data = {}
    if hashlib.sha256(archive.read_bytes()).hexdigest() != DIGEST:
        raise ValueError("Wrong libheif release or checksum")
    with tarfile.open(archive, "r:gz") as tar:
        for file in tar:
            if not file.isfile():
                continue
            relative = file.name.removeprefix(f"libheif-{VERSION}/")
            if relative.endswith((".h", ".h.in", ".cc", ".c", ".go", ".js", "CMakeLists.txt",
                                  "CMakePresets.json", "README.md")):
                data[relative] = tar.extractfile(file).read().decode("utf-8")
    return data


def loc(file, line):
    return f"{file}#L{line}"


def anchor(data, file, phrase):
    text = data[file]
    return loc(file, text.count("\n", 0, text.index(phrase)) + 1)


def compact(text):
    return " ".join(re.sub(r'/\*.*?\*/|//[^\n]*', ' ', text, flags=re.S).split())


def phase_for(group, name=""):
    # Track the underlying work separately from the final ABI checks.
    if group in ("decoding", "encoding", "image", "image_handle", "properties", "context",
                 "experimental", "items", "color", "components", "brands"):
        for phase, terms in [
            ("P10", ("gimi", "sequence", "editlist")),
            ("P11", ("unci_", "uncC", "cmpd_")),
            ("P12", ("progress", "cancel_decoding", "strict_decoding", "autocorrect",
                     "decoder_id", "num_library_threads", "descriptor", "get_encoder",
                     "have_encoder", "have_decoder", "encoder_list", "encoder_parameter",
                     "set_parameter", "get_parameter", "logging_level", "has_default")),
            ("P8", ("transform", "orientation", "overlay", "tiled_image", "pyramid", "decoding_threads")),
            ("P6", ("pixel_aspect", "chroma_location", "chroma_up", "chroma_down", "chroma_algorithm",
                    "bits_per_pixel", "preferred_decoding", "color_conversion_options")),
            ("P9", ("camera_", "sensor_", "bayer_", "polarization_", "color_profile", "nclx",
                    "ambient_viewing", "white_luminance", "content_light_level", "mastering_display",
                    "hdr_to", "colr_", "raw_property", "property_raw", "user_description",
                    "property_uuid", "extended_language", "mime_item", "uri_item")),
            ("P7", ("alpha", "primary_image", "top_level_image", "image_handle", "brand",
                    "set_unif", "mini_format")),
        ]:
            if any(t in name for t in terms):
                return phase
    if group in ("sequences", "tai_timestamps", "omaf", "regions", "text"):
        return "P10"
    if group in ("tiling", "properties", "experimental"):
        return "P8"
    if group in ("aux_images", "entity_groups", "items", "image_handle"):
        return "P7"
    if group in ("components", "uncompressed"):
        return "P11"
    if group in ("metadata", "color"):
        return "P9"
    if group in ("image", "encoding", "decoding"):
        return "P6"
    return "P12"


# Rust analogues are deliberately independent of C ABI coverage.
ANALOGUES = {}


def relate(names, note, file):
    for name in names.split():
        ANALOGUES["heif_" + name] = (note, file)


relate("read_main_brand read_minor_version_brand has_compatible_brand list_compatible_brands main_brand",
       "FileType 解析品牌和版本，保留未知品牌", "crates/heif-core/src/file_type.rs")
relate("context_read_from_memory_without_copy context_get_primary_image_ID context_get_primary_image_handle "
       "image_handle_get_item_id image_handle_get_ispe_width image_handle_get_ispe_height "
       "item_get_item_type item_get_item_data image_handle_get_nclx_color_profile",
       "PrimaryItem 仅定位主图及关联属性，连续区间可借用", "crates/heif-core/src/item.rs")
relate("image_handle_get_luma_bits_per_pixel image_handle_get_chroma_bits_per_pixel",
       "PrimaryItem 可读 pixi，AVIF 和 HEIC 解码时另查 8/10/12 位配置与实帧，缺通用查询",
       "crates/heif-core/src/item.rs crates/heif-avif/src/native.rs crates/heif-heic/src/native.rs docs/p6-12bit.zh-CN.md")
relate("check_filetype has_compatible_filetype", "按路径筛选品牌，缺少统一格式探测",
       "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs")
relate("context_set_major_brand context_add_compatible_brand",
       "FileType::new 能独立写入品牌，无法更改已编码文件", "crates/heif-core/src/file_type.rs")
relate("item_get_transformation_properties item_get_property_transform_crop_borders",
       "PrimaryItem 识别变换，HEIC 支持受限 clap", "crates/heif-heic/src/aperture.rs")
relate("image_get_colorspace image_get_chroma_format image_get_width image_get_height "
       "image_get_plane_readonly image_get_plane_readonly2",
       "PlaneView 可在回调内借用可见行并查询各平面尺寸，10/12 位按本机字节序读取，缺通用通道视图",
       "crates/heif-pixels/src/lib.rs crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs docs/p6-12bit.zh-CN.md")
relate("decode_image", "HEIC 和 AVIF 的 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 单图支持 RGB8、连续和借用平面。"
       "decode_planar_into 可复用输出切片，缺宽通道 RGB 和通用解码选项",
       "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs benchmarks/libheif/test_p6.py "
       "docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md")
relate("image_create image_add_plane image_add_plane_safe",
       "Rust 的 PlanarImage 和 PlanarInfo 描述紧排平面，缺通用 C 分配器、逐通道分配与上下文预算",
       "crates/heif-pixels/src/lib.rs docs/p6-buffers.zh-CN.md")
relate("image_get_plane image_get_plane2",
       "decode_planar_into 可写入调用方切片，10/12 位采用小端字，未提供可变 C 通道指针或自定义步长",
       "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md")
relate("image_get_bits_per_pixel image_get_bits_per_pixel_range",
       "AVIF 和 HEIC 可按 Format 查询 8/10/12 位有效深度与每样本字节数，缺通用按通道查询",
       "crates/heif-pixels/src/lib.rs crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs docs/p6-12bit.zh-CN.md")
relate("image_get_primary_width image_get_primary_height image_get_nclx_color_profile",
       "Image 返回宽、高和源 NCLX，缺少通用图像对象", "crates/heif-pixels/src/lib.rs")
relate("context_encode_image",
       "HEIC 和 AVIF 支持 RGB8 及 8/10 位单色、4:2:0、4:2:2 和 4:4:4 原生平面，拒绝 12 位编码输入。"
       "仅 HEIC 支持 encode_planar_in_place，校验通过后消耗输入样本",
       "crates/heif-avif/src/encoder.rs crates/heif-heic/src/encoder.rs docs/p6-native.zh-CN.md "
       "docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md")
relate("encoder_set_lossy_quality",
       "HEIC 和 AVIF 支持 RGB8 及 8/10 位单色、4:2:0、4:2:2 和 4:4:4 原生平面，支持有损质量参数",
       "crates/heif-avif/src/encoder.rs crates/heif-heic/src/encoder.rs docs/p6-native.zh-CN.md")
relate("encoder_set_lossless", "encode_lossless 保留 RGB8，EncodeMode::Lossless 保留 8/10 位单色、4:2:0、4:2:2 和 4:4:4 原生样本",
       "crates/heif-avif/src/encoder.rs crates/heif-heic/src/encoder.rs docs/p6-encode.zh-CN.md docs/p6-native.zh-CN.md")
relate("image_set_nclx_color_profile", "8/10 位原生平面编码写全范围 1/13/6，RGB8 无损写 1/13/0，缺通用颜色配置",
       "crates/heif-core/src/single.rs")
relate("context_write", "编码时返回完整 AVIF 或 HEIC，未提供通用写回调",
       "crates/heif-core/src/single.rs")
relate("image_extend_padding_to_size", "HEIC 编码可扩展 RGB8、单色与 YUV 平面边缘。原地编码可按 planar_input_capacity "
       "预留单色和 YUV 输入容量，缺通用可变平面接口",
       "crates/heif-pixels/src/i420.rs crates/heif-pixels/src/encode.rs crates/heif-heic/src/encoder/in_place.rs docs/p6-buffers.zh-CN.md")
relate("image_handle_get_width image_handle_get_height",
       "HEIC 对齐裁剪后可取得显示尺寸", "crates/heif-heic/src/aperture.rs")


def stage(group, name):
    phase = phase_for(group, name)
    return phase + " → P12" if phase != "P12" else phase


def api_row(kind, group, name, detail, source):
    note, evidence = ANALOGUES.get(name, ("缺少对应的 C 接口", ""))
    if kind == "C++":
        note = "缺少原版 C++ 包装层的兼容入口"
    elif kind == "扩展声明":
        note = "实验头文件中无导出标记" if group == "experimental" else "插件外部变量，常规构建未导出"
    elif kind == "实验函数":
        note = "需单独启用实验接口并对照"
    elif kind not in ("C 函数", "C 数据"):
        note = "未提供兼容头文件和类型布局"
    return Row(kind, group, name, detail, "未实现", "未验证", note, evidence, stage(group, name), source)


def feature_rows(data):
    """Curated behavior and evidence. An anchor change requires human review."""
    table = ROOT / "tools/compatibility/features.tsv"
    for line in table.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        group, name, detail, impl, check, gap, evidence, phase, path, phrase = line.split("\t")
        if path.startswith("heif_"):
            path = API + path + ".h"
        yield Row("功能", group, name, detail, impl, check, gap, evidence, phase,
                  anchor(data, path, phrase))
