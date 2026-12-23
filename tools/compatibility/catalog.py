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
INDEX = "crates/heif-core/src/item/index.rs crates/heif-core/tests/items/index.rs"
ALPHA_REFERENCE = "tools/compatibility/alpha.rs tools/compatibility/alpha.c docs/p7-alpha.zh-CN.md"
ALPHA_BENCH = "benchmarks/libheif/p7.py docs/alpha-full.zh-CN.md"
OWNED_ALPHA = "tools/compatibility/owned_alpha.rs docs/owned-alpha.zh-CN.md"
MULTI_REFERENCE = "tools/compatibility/multi_image.rs tools/compatibility/multi_image.c docs/p7-relationships.zh-CN.md"
COLLECTION = ("crates/heif-core/src/pair/collection.rs crates/heif-core/tests/pair/collection.rs "
              "docs/p7-collections.zh-CN.md tools/compatibility/alpha.rs tools/compatibility/alpha.c")
RELATIONSHIPS = ("crates/heif-core/src/pair/collection.rs crates/heif-core/src/pair/collection/import.rs "
                 "crates/heif-core/tests/pair/relationships.rs " + MULTI_REFERENCE)
AUXILIARIES = INDEX + " crates/heif-core/src/item.rs crates/native/rgba.rs " + MULTI_REFERENCE
RGBA = "crates/native/rgba.rs crates/heif-pixels/src/color/rgba.rs crates/heif-pixels/src/color/wide.rs " + ALPHA_REFERENCE
ALPHA = "crates/native/encode_rgba.rs crates/heif-core/src/pair.rs crates/heif-pixels/src/encode.rs " + ALPHA_REFERENCE
REGION = "crates/heif-pixels/src/region.rs crates/heif-pixels/tests/region.rs"
DECODE = "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs"
ENCODE = "crates/heif-avif/src/encoder.rs crates/heif-heic/src/encoder.rs"
WIDE = "docs/p6-encode12-wide.zh-CN.md"

relate("context_read_from_memory_without_copy context_get_primary_image_ID context_get_primary_image_handle "
       "image_handle_get_item_id image_handle_is_primary_image",
       "ImageIndex 借用输入，可按 primary_id 和 primary 查询主图，未提供 C 上下文或句柄", INDEX)
relate("context_get_number_of_items context_get_list_of_item_IDs item_get_item_type item_is_item_hidden",
       "ImageIndex::items 按 ID 列出图像和非图像项目，item 可查类型和隐藏标记，限 infe v2/v3", INDEX)
relate("context_add_item",
       "ImageCollection::append 追加同编码标准单图，replace 替换图片及其属性并保留 ID 和有效引用。"
       "缺非图像项目和任意类型的添加接口", RELATIONSHIPS)
relate("item_add_raw_property item_get_property_raw_size item_get_property_raw_data item_get_property_uuid_type",
       "ImageCollection::from_file 在限定布局下保留 pixi 后的非必要扩展和 UUID。"
       "拒绝未知必要属性，未公开通用原始属性读写接口",
       "crates/heif-core/src/pair/collection/import.rs crates/heif-core/tests/pair/relationships.rs "
       "docs/p7-relationships.zh-CN.md")
relate("context_get_number_of_top_level_images context_is_top_level_image_ID context_get_list_of_top_level_image_IDs",
       "ImageIndex::top_level_images 排除隐藏图、缩略图与辅助图，ItemInfo::is_top_level 可逐项查询。"
       "mux_images 按输入顺序分配 ID，最多 1000 张同编码图片，可混排采样、位深和色彩配置",
       INDEX + " " + COLLECTION + " " + MULTI_REFERENCE)
relate("context_get_image_handle",
       "ImageIndex::resolve 按 ID 取图。decode_item 和 decode_item_planar 读取不透明图像，"
       "decode_item_rgba、decode_item_planar_with_alpha 和 decode_item_wide_rgba 可读取带 Alpha 的图像。"
       "缺通用图像句柄", DECODE + " " + AUXILIARIES)
relate("image_handle_get_number_of_thumbnails image_handle_get_list_of_thumbnail_IDs image_handle_get_thumbnail",
       "ImageIndex::thumbnails 按 thmb 引用顺序列出缩略图 ID，decode_item 和 decode_item_planar 可按 ID 解码",
       INDEX + " " + DECODE + " " + MULTI_REFERENCE)
relate("context_encode_thumbnail",
       "encode_with_thumbnail 对 RGB8 等比缩小并向下取偶，mux_thumbnail 可关联两份同格式单图。尚无通用图像句柄",
       "crates/native/thumbnail.rs crates/heif-core/tests/pair.rs " + MULTI_REFERENCE)
relate("context_assign_thumbnail",
       "ImageCollection::set_thumbnail 可给同一顶层图绑定多张缩略图，支持改绑和 detach。宽高均须小于父图",
       RELATIONSHIPS)
relate("context_set_primary_image",
       "ImageIndex::file_with_primary 仅改写副本的 pitm，要求可见、无保护、无出向引用和辅助图的独立图像。"
       "ImageCollection::set_primary 可选择带辅助图的顶层图，写出时按新主图设置 pitm 和 ftyp",
       INDEX + " " + RELATIONSHIPS)
relate("context_get_item_references",
       "ImageIndex::references 按文件顺序遍历 iref，保留重复目标，未实现 C 引用数组", INDEX)
relate("context_add_item_reference context_add_item_references",
       "ImageCollection::from_file 可重新打开限定布局的集合。set_thumbnail、set_alpha、set_depth 和 detach "
       "编辑 thmb、auxl 及反向 prem，写入限每条引用一个目标，缺任意类型和多目标写入", RELATIONSHIPS)
relate("image_handle_has_depth_image image_handle_get_number_of_depth_images image_handle_get_list_of_depth_image_IDs "
       "image_handle_get_depth_image_handle",
       "ImageIndex::depth_image_id 识别 HEVC 和 MPEG-B 深度类型，每张父图至多一张。"
       "decode_depth 按父图 ID 解码原生深度平面，尺寸和位深可不同，缺深度表示信息和 C 句柄", AUXILIARIES)
relate("image_handle_get_number_of_auxiliary_images image_handle_get_list_of_auxiliary_image_IDs",
       "ImageIndex::auxiliary_images 枚举全部 auxl。可按 alpha_image_id 或 depth_image_id 排除一种，"
       "other_auxiliary_images 同时排除两者。缺通用 C 过滤参数", AUXILIARIES)
relate("image_handle_get_auxiliary_image_handle image_handle_get_auxiliary_type",
       "ImageIndex::auxiliary_type 借用 auxC 类型，不含终止符和子类型。decode_item_planar 可按辅助图 ID "
       "解码受支持的图片，缺通用句柄和子类型解释", AUXILIARIES)
relate("image_handle_has_alpha_channel image_handle_is_premultiplied_alpha image_is_premultiplied_alpha",
       "ImageIndex::alpha_image_id 从多辅助图中识别 Alpha 并核对反向 prem。decode_planar_with_alpha 要求"
       "同编码、同尺寸、同位深的 8/10/12 位单色 Alpha。decode_rgba 和 decode_wide_rgba 在缺失时补全不透明值",
       RGBA + " " + INDEX + " " + MULTI_REFERENCE)
relate("image_set_premultiplied_alpha",
       "encode_rgba_with_options 和 encode_planar_with_alpha 按 AlphaOptions.premultiplied 写入 prem。"
       "ImageCollection::set_alpha 可修改此标记。调用方须提供对应样本，无自动预乘或反预乘处理",
       ALPHA + " " + RELATIONSHIPS)
relate("image_handle_get_ispe_width image_handle_get_ispe_height item_get_item_data image_handle_get_nclx_color_profile",
       "PrimaryItem 和 ImageIndex::resolve 可读取所选独立图像的属性和数据，连续区间可借用，缺通用项目读取",
       "crates/heif-core/src/item.rs " + INDEX)
relate("image_get_pixel_aspect_ratio image_handle_get_pixel_aspect_ratio",
       "PrimaryItem 保留 pasp 原始间距，pixel_aspect_ratio_or_default 在缺失时返回 1:1，未附加到解码图像",
       "crates/heif-core/src/item.rs crates/heif-core/tests/items.rs")
relate("image_set_pixel_aspect_ratio image_handle_set_pixel_aspect_ratio",
       "SingleImage::with_pixel_aspect_ratio 可在封装时写 pasp，等间距省略，缺少原位修改句柄的入口",
       "crates/heif-core/src/single.rs crates/heif-core/tests/items.rs")
relate("image_handle_get_luma_bits_per_pixel image_handle_get_chroma_bits_per_pixel",
       "PrimaryItem 可读 pixi，AVIF 和 HEIC 解码时另查 8/10/12 位配置与实帧，缺通用查询",
       "crates/heif-core/src/item.rs crates/heif-avif/src/native.rs crates/heif-heic/src/native.rs docs/p6-12bit.zh-CN.md")
relate("check_filetype has_compatible_filetype", "按路径筛选品牌，缺少统一格式探测",
       "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs")
relate("context_set_major_brand context_add_compatible_brand",
       "FileType::new 能独立生成品牌。ImageCollection 切换主图后写出对应品牌，不能任意指定品牌",
       "crates/heif-core/src/file_type.rs " + RELATIONSHIPS)
relate("item_get_transformation_properties item_get_property_transform_crop_borders",
       "PrimaryItem 识别变换，HEIC 支持受限 clap", "crates/heif-heic/src/aperture.rs")
relate("image_get_colorspace image_get_chroma_format image_get_width image_get_height image_has_channel "
       "image_get_plane_readonly image_get_plane_readonly2",
       "PlaneView 可在回调内借用可见行并查询各平面尺寸，with_decoded_alpha_planes 同时借用颜色和单色 Alpha。"
       "10/12 位按本机字节序读取，缺通用通道视图",
       "crates/heif-pixels/src/lib.rs " + DECODE + " docs/p6-12bit.zh-CN.md " + RGBA)
relate("decode_image", "HEIC 和 AVIF 的 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 支持 RGB8、宽通道 RGB(A)、"
       "连续或借用平面。decode_planar_into 复用输出。单张同位深单色 Alpha 支持 decode_planar_with_alpha、"
       "decode_planar_with_alpha_into 和 decode_wide_rgba，decode_rgba 限 8 位。"
       "支持按 ID 解码 RGBA、带 Alpha 原生平面及独立深度图，缺通用解码选项",
       DECODE + " " + RGBA + " " + MULTI_REFERENCE + " benchmarks/libheif/test_p6.py docs/p6-buffers.zh-CN.md "
       "docs/p6-12bit.zh-CN.md " + WIDE + " " + OWNED_ALPHA + " " + ALPHA_BENCH)
relate("context_set_max_decoding_threads context_get_max_decoding_threads",
       "Rust 主图解码的 *_with_threads 或 *_and_threads 指定 1–64 个编解码器线程，未提供上下文级分块线程设置",
       DECODE + " " + RGBA)
relate("image_create image_add_plane image_add_plane_safe",
       "PlanarImage::from_planes 按字节步长导入单色或 YUV 数据，输出紧排，缺通用 C 分配器、逐通道分配与上下文预算",
       REGION + " crates/heif-pixels/src/lib.rs docs/p6-buffers.zh-CN.md")
relate("image_get_plane image_get_plane2",
       "decode_planar_into 写入紧排切片，PlaneView::copy_to_planes 支持逐平面字节步长，"
       "decode_planar_with_alpha_into 分别复用颜色和 Alpha 切片，容量不足时均保持原样。"
       "10/12 位输出采用小端字，未提供可变 C 通道指针",
       DECODE + " " + REGION + " docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md " + RGBA)
relate("image_get_bits_per_pixel image_get_bits_per_pixel_range",
       "Format 区分 8/10/12 位和存储字节数。WideImage 用 16 位字存放有效 10 或 12 位，缺通用按通道查询",
       "crates/heif-pixels/src/lib.rs crates/heif-pixels/src/color/wide.rs docs/p6-12bit.zh-CN.md " + WIDE)
relate("image_scale_image",
       "Image::scale 和 PlanarImage::scale 对 RGB8 和 8/10/12 位原生平面做近邻缩放，未覆盖任意通道组合",
       "crates/heif-pixels/src/scale.rs crates/heif-pixels/tests/scale.rs crates/heif-pixels/tests/scale_reference.c")
relate("image_crop",
       "PlanarImage::crop 返回新图，起点不对齐时先双线性上采样到 4:4:4，未提供原位裁剪", REGION)
relate("image_extract_area",
       "PlanarImage::extract_area 要求起点在图内，色度起点向上取整，右下越界部分填零", REGION)
relate("image_extend_to_size_fill_with_zero",
       "PlanarImage::extend_with_zero 在副本的右侧和下侧补零，未提供通用图像的原位扩展", REGION)
relate("image_get_primary_width image_get_primary_height image_get_nclx_color_profile",
       "Image 返回宽、高和源 NCLX，缺少通用图像对象", "crates/heif-pixels/src/lib.rs")
relate("context_encode_image",
       "HEIC 和 AVIF 支持 RGB8 及 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 原生平面。"
       "encode_rgba_with_options 和 encode_planar_with_alpha 分别为 RGBA8 和全范围 1/13/6 原生平面写入同编码、"
       "同尺寸、同位深单色 Alpha。仅 HEIC 不透明平面支持 encode_planar_in_place，校验通过后消耗输入样本",
       ENCODE + " " + ALPHA + " docs/p6-native.zh-CN.md docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md " + WIDE
       + " " + ALPHA_BENCH)
relate("encoder_set_lossy_quality",
       "HEIC 和 AVIF 的 RGB8、RGBA8 及 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 原生平面支持质量参数 0–100，"
       "AlphaOptions 可分别设置颜色与 Alpha 质量，HEIC 的独立质量是 Rust 扩展",
       ENCODE + " " + ALPHA + " docs/p6-native.zh-CN.md " + WIDE)
relate("encoder_set_lossless", "encode_lossless 保留 RGB8，EncodeMode::Lossless 保留 RGBA8 或 8/10/12 位单色、"
       "4:2:0、4:2:2 和 4:4:4 原生样本。AlphaOptions 可分别选择颜色与 Alpha 的无损模式",
       ENCODE + " " + ALPHA + " docs/p6-encode.zh-CN.md docs/p6-native.zh-CN.md " + WIDE)
relate("image_set_nclx_color_profile", "8/10/12 位原生平面编码写全范围 1/13/6，RGB8 无损写 1/13/0，缺通用颜色配置",
       "crates/heif-core/src/single.rs")
relate("context_write",
       "mux_images 封装同编码混排单图，ImageCollection::write 可写出带缩略图、Alpha 和深度图的 AVIF 或 HEIC "
       "内存文件，未提供通用写回调", "crates/heif-core/src/single.rs crates/heif-core/src/pair.rs " + RELATIONSHIPS)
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
