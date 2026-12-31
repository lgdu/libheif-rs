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
            ("P10", ("gimi", "sequence", "editlist", "camera_")),
            ("P11", ("unci_", "uncC", "cmpd_")),
            ("P12", ("progress", "cancel_decoding", "strict_decoding", "autocorrect",
                     "decoder_id", "num_library_threads", "descriptor", "get_encoder",
                     "have_encoder", "have_decoder", "encoder_list", "encoder_parameter",
                     "set_parameter", "get_parameter", "logging_level", "has_default")),
            ("P8", ("transform", "orientation", "overlay", "tiled_image", "pyramid", "decoding_threads")),
            ("P6", ("pixel_aspect", "chroma_location", "chroma_up", "chroma_down", "chroma_algorithm",
                    "bits_per_pixel", "preferred_decoding", "color_conversion_options")),
            ("P9", ("sensor_", "bayer_", "polarization_", "color_profile", "nclx",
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


UNCOMPRESSED = ("crates/heif-core/src/uncompressed.rs crates/heif-core/src/uncompressed/file.rs"
                " crates/heif-core/src/uncompressed/storage.rs docs/uncompressed.zh-CN.md"
                " docs/uncompressed-interop.csv")
relate("image_get_number_of_used_components image_get_used_component_ids image_get_component_width"
       " image_get_component_height image_get_component_type image_get_component_datatype"
       " image_get_component_bits_per_pixel image_add_component image_get_component_readonly image_get_component"
       " image_handle_get_number_of_components image_handle_get_used_component_ids image_handle_get_component_type"
       " image_handle_get_component_bits_per_pixel image_handle_get_component_datatype",
       "Rust 用 Layout 和 Image 按 uncC 顺序读写分量。下标从 0 开始，滤色点单列。缺 C 分量 ID 和指针接口", UNCOMPRESSED)
relate("image_set_bayer_pattern image_get_bayer_pattern_size image_get_bayer_pattern image_add_bayer_component",
       "Rust 用 BayerPattern 和 Site 读写 RGB 滤色排列与增益。缺 C 接口", UNCOMPRESSED)
relate("context_add_empty_unci_image",
       "Rust 用 Layout::blank 构造整图，再写 unci。缺增量添加图块和 C 接口", UNCOMPRESSED)

relate("read_main_brand read_minor_version_brand has_compatible_brand list_compatible_brands main_brand",
       "FileType 解析品牌和版本，保留未知品牌", "crates/heif-core/src/file_type.rs")
AVIF_TRACK = "docs/avif-edits.csv docs/avif-delay.csv benchmarks/avif-gain/playback.py crates/heif-core/src/sequence/edits.rs docs/avif-seek.csv benchmarks/avif-gain/seek.py benchmarks/avif-gain/seek.rs benchmarks/avif-gain/test_sequence.py docs/avif-sequence.zh-CN.md docs/avif-tracks.csv docs/avif-sequence.csv crates/heif-core/src/sequence.rs crates/heif-core/src/sequence/tracks.rs crates/heif-core/src/sequence/packets.rs crates/heif-core/tests/sequence.rs benchmarks/avif-gain/sequence.py benchmarks/avif-gain/official.cc benchmarks/avif-gain/official.rs"
AVIF_SEQUENCE = AVIF_TRACK + " crates/heif-avif/src/native/sequence/codec.rs crates/heif-avif/src/native/sequence/seek.rs crates/heif-avif/src/native/sequence.rs crates/heif-avif/src/bridge.c crates/heif-avif/tests/sequence.rs benchmarks/avif-gain/selection-libavif.c"
HEIC_TRACK = "docs/heic-reorder.zh-CN.md docs/heic-reorder.csv benchmarks/heic-public/reorder.py benchmarks/heic-public/test_reorder.py crates/heif-core/src/sequence/composition.rs crates/heif-heic/tests/sequence/reorder.rs docs/heic-seek.zh-CN.md docs/heic-seek.csv docs/heic-seek-aux.csv benchmarks/heic-public/seek-samples.csv benchmarks/heic-public/seek.py benchmarks/heic-public/seek.rs benchmarks/heic-public/seek_aux.py benchmarks/heic-public/test_seek.py crates/heif-core/src/sequence/hevc/groups.rs crates/heif-heic/tests/sequence/seek.rs docs/heic-sequence.zh-CN.md docs/heic-sequence.csv crates/heif-core/src/sequence/hevc.rs crates/heif-heic/tests/sequence.rs benchmarks/heic-public/sequence.py benchmarks/heic-public/test_sequence.py benchmarks/heic-public/sequence.rs benchmarks/heic-public/reference.cc"
HEIC_SEQUENCE = HEIC_TRACK + " crates/heif-heic/src/sequence/seek.rs crates/heif-heic/src/hevc/restart.rs crates/heif-heic/src/sequence.rs crates/heif-heic/src/native/sequence.rs crates/heif-heic/src/hevc.rs"
PLAYER_EXPORT = "docs/sequence-remux.csv docs/sequence-remux.zh-CN.md benchmarks/sequence/remux.py benchmarks/sequence/remux.rs docs/sequence-export.csv docs/sequence-export-alpha.csv docs/sequence-export.zh-CN.md crates/heif-core/src/sequence/export.rs crates/heif-core/tests/sequence/export.rs crates/native/player.rs benchmarks/sequence/export.py benchmarks/sequence/export_alpha.py benchmarks/sequence/gst_alpha.py docs/sequence-joint.csv docs/sequence-preview.csv docs/sequence-preview-public.csv docs/sequence-joint.zh-CN.md crates/heif-core/src/sequence/write/audio.rs crates/heif-sequence/src/playback.rs crates/heif-sequence/examples/alpha_playback.rs benchmarks/sequence/joint.py benchmarks/sequence/joint.rs benchmarks/sequence/gst_joint.py benchmarks/sequence/preview_public.py docs/sequence-audio.csv docs/sequence-vfr.csv docs/sequence-vfr-rgb.csv docs/sequence-audio.zh-CN.md benchmarks/sequence/audio.py benchmarks/sequence/audio.rs benchmarks/sequence/vfr_rgb.py"
LEGACY_ALPHA = "docs/sequence-legacy-alpha.csv docs/sequence-legacy-alpha.zh-CN.md docs/sequence-legacy-controls.csv benchmarks/sequence/legacy.py benchmarks/sequence/legacy.rs crates/heif-core/tests/sequence_legacy.rs"
PLAYERS = "docs/sequence-players.csv docs/sequence-players.zh-CN.md benchmarks/sequence/player-samples.csv benchmarks/sequence/players.py benchmarks/sequence/player.rs benchmarks/sequence/gst_player.py benchmarks/sequence/test_players.py"
TIMELINE = "docs/sequence-timeline.zh-CN.md docs/sequence-timeline.csv benchmarks/sequence/timeline.py benchmarks/sequence/timeline.rs"
ANNOTATION_UPDATES = " docs/annotation-updates.zh-CN.md docs/annotation-updates.csv benchmarks/sequence/updates.py benchmarks/sequence/updates.rs benchmarks/sequence/updates.inc crates/heif-core/src/compression.rs crates/heif-core/src/item/regions/write/import.rs crates/heif-sequence/src/lib.rs"
MOVIE_UPDATES = ANNOTATION_UPDATES + " docs/annotation-public.csv benchmarks/sequence/updates_public.py benchmarks/sequence/main.rs benchmarks/sequence/tracks.inc crates/heif-core/src/sequence/write/annotations/edit.rs crates/heif-core/tests/sequence_writer.rs"
ANNOTATION_CHECKS = "benchmarks/sequence/annotations.inc benchmarks/sequence/annotations.rs benchmarks/sequence/annotations.py docs/annotations.csv docs/annotations.zh-CN.md"
ITEM_ANNOTATIONS = ANNOTATION_CHECKS + " crates/heif-core/src/annotations.rs crates/heif-core/src/item/annotations.rs crates/heif-core/src/item/regions/write.rs crates/heif-core/tests/pair/annotations.rs"
SAMPLE_ANNOTATIONS = ANNOTATION_CHECKS + " crates/heif-core/src/annotations.rs crates/heif-core/src/sequence/annotations.rs crates/heif-core/src/sequence/write/annotations.rs crates/heif-core/tests/sequence_writer.rs"
relate("image_handle_get_number_of_text_items image_handle_get_list_of_text_item_ids context_get_text_item "
       "text_item_get_id text_item_get_content text_item_get_property_extended_language image_handle_add_text_item "
       "text_item_release text_item_set_extended_language",
       "ImageIndex::text_item_ids 枚举关联，text_item 读取 MIME、正文与语言。AnnotationWriter::add_text 可绑定多图。P10.25 支持限长读取 UTF-8 和按 ID 替换，含 Deflate、zlib 与 Brotli。原版需启用相应库", ITEM_ANNOTATIONS + ANNOTATION_UPDATES)
relate("item_get_mime_item_content_type item_get_mime_item_content_encoding context_add_mime_item "
       "metadata_compression_method_supported",
       "P10.25 仅支持 text 引用的 UTF-8 MIME 图注。text_compression 查询编码，text_item_with_limit 限长解压。"
       "add_text_with_compression 写入原文、Deflate、zlib 或 Brotli。未提供通用二进制项及压缩能力查询", ITEM_ANNOTATIONS + ANNOTATION_UPDATES)
relate("image_handle_get_omaf_image_projection image_handle_set_omaf_image_projection "
       "image_get_omaf_image_projection image_set_omaf_image_projection",
       "ImageIndex::item_metadata 读 OmafProjection，AnnotationWriter::set_item_metadata 写入。Flat 省略 prfr，保留 2 到 31。属性与解码像素分开", ITEM_ANNOTATIONS)
relate("image_set_gimi_component_content_id image_handle_get_gimi_content_id image_handle_set_gimi_content_id "
       "image_handle_has_gimi_component_content_ids image_handle_get_gimi_component_content_id image_handle_set_gimi_component_content_id",
       "ItemMetadata::content_id 和 component_ids 分别对应两种 UUID 属性，按组件序号保留空位。原版组件接口需启用非压缩编解码支持", ITEM_ANNOTATIONS)
relate("tai_clock_info_alloc tai_clock_info_copy tai_clock_info_release tai_timestamp_packet_alloc "
       "tai_timestamp_packet_copy tai_timestamp_packet_release",
       "TaiClockInfo 和 TaiTimestamp 是可复制值，to_packet 与 from_packet 读写九字节时间戳及三个标志位", ITEM_ANNOTATIONS)
relate("item_set_property_tai_clock_info item_get_property_tai_clock_info item_set_property_tai_timestamp "
       "item_get_property_tai_timestamp image_set_tai_timestamp image_get_tai_timestamp",
       "ItemMetadata 读写图像 taic 与 itai，动画使用 SampleMetadata::timestamp。按 ID 或物理样本号访问，未在像素对象上挂接属性", ITEM_ANNOTATIONS + " " + SAMPLE_ANNOTATIONS)
relate("track_options_set_interleaved_sample_aux_infos track_get_number_of_sample_aux_infos track_get_sample_aux_info_types",
       "SequenceTrack::auxiliary_types 枚举类型与参数。SequenceMuxer::set_track_metadata 支持连续存放或按样本交错，其他类型用 AuxiliaryStream 保存原始字节。P10.25 rewrite_annotations 重建连续布局的 saiz 和 saio", SAMPLE_ANNOTATIONS + MOVIE_UPDATES)
relate("track_options_set_gimi_track_id track_get_gimi_track_content_id track_options_enable_sample_gimi_content_ids "
       "image_get_gimi_sample_content_id raw_sequence_sample_get_gimi_sample_content_id image_set_gimi_sample_content_id "
       "raw_sequence_sample_set_gimi_sample_content_id",
       "SequenceMovie::track_metadata 及 SequenceMuxer::set_track_metadata 区分轨道 URI 内容 ID 和逐样本 suid，AuxiliaryOptions 可要求每个样本都有 ID。P10.25 按原轨道 ID 同步更新内容标识", SAMPLE_ANNOTATIONS + MOVIE_UPDATES)
relate("track_options_enable_sample_tai_timestamps track_get_tai_clock_info_of_first_cluster "
       "raw_sequence_sample_has_tai_timestamp raw_sequence_sample_get_tai_timestamp raw_sequence_sample_set_tai_timestamp",
       "TrackMetadata::clocks 对应各样本描述，samples 按解码顺序读写 stai。AuxiliaryOptions 可要求每个样本都有时间戳。P10.25 支持更新已有时钟和时间戳", SAMPLE_ANNOTATIONS + MOVIE_UPDATES)

REGION_ITEMS = "crates/heif-core/src/item/regions.rs crates/heif-core/src/item/regions/transform.rs crates/heif-core/src/item/regions/write.rs crates/heif-core/src/item/index.rs crates/native/rgba.rs crates/heif-core/tests/pair/regions.rs benchmarks/sequence/regions.inc benchmarks/sequence/regions.rs benchmarks/sequence/regions.py docs/regions.csv docs/regions.zh-CN.md"
relate("image_handle_get_number_of_region_items image_handle_get_list_of_region_item_ids context_get_region_item "
       "region_item_get_id region_item_get_reference_size region_item_get_number_of_regions "
       "region_item_get_list_of_regions region_get_type region_item_release region_release region_release_many",
       "ImageIndex::region_item_ids 按关联枚举，region_item 按 ID 返回 RegionItem 及有序 Region 列表。由 Rust 自动释放", REGION_ITEMS)
relate("region_get_point region_get_rectangle region_get_ellipse region_get_polygon_num_points "
       "region_get_polygon_points region_get_polyline_num_points region_get_polyline_points",
       "Region 直接保存带符号坐标、无符号尺寸及多边形或折线顶点，顶点数由 Vec 给出", REGION_ITEMS)
relate("region_get_point_transformed region_get_rectangle_transformed region_get_ellipse_transformed "
       "region_get_polygon_points_transformed region_get_polyline_points_transformed",
       "ImageIndex::region_transform 按像素映射 point 和有向 extent。libheif_region_transform 复现原版四分之一圈横坐标差异", REGION_ITEMS)
relate("region_get_referenced_mask_ID region_get_inline_mask_data_len region_get_inline_mask_data region_get_mask_image",
       "Region 保留内联字节及引用 ID。decode_region_mask 读二值、mski 或同编码 Y，原版 6 项颜色转换失败改对照原生 Y。P10.25 支持 Deflate、跨编码和派生图，原版不解压内联蒙版，灰色 iovl 另验三通道", REGION_ITEMS + ANNOTATION_UPDATES)
relate("image_handle_add_region_item region_item_add_region_point region_item_add_region_rectangle "
       "region_item_add_region_ellipse region_item_add_region_polygon region_item_add_region_polyline",
       "RegionWriter::add_regions 给静图添加含五类几何的 RegionItem，保留原图 ID 和码流。P10.25 replace_regions 支持修改已有区域项及动画封面", REGION_ITEMS + MOVIE_UPDATES)
relate("region_item_add_region_referenced_mask region_item_add_region_inline_mask_data region_item_add_region_inline_mask",
       "RegionWriter::add_mask 与 add_regions 写入有序 mask 引用。Region::inline_mask 取高位并按声明尺寸裁剪或补零。P10.25 add_encoded_mask 导入异编码和派生蒙版，add_regions_with_compression 支持 Deflate", REGION_ITEMS + ANNOTATION_UPDATES)
CALIBRATION = "docs/sequence-calibration.zh-CN.md docs/sequence-calibration.csv docs/camera-projection.csv benchmarks/sequence/calibration.py benchmarks/sequence/camera.rs benchmarks/sequence/camera.inc crates/heif-core/src/depth/camera.rs crates/heif-core/src/sequence/calibration.rs crates/heif-core/src/item/regions/transform.rs crates/heif-core/src/pair/collection/transforms.rs crates/heif-core/src/sequence/movie.rs crates/heif-core/src/sequence/write/mux.rs crates/heif-core/src/sequence/export.rs crates/heif-core/tests/sequence/export.rs crates/heif-core/tests/depth.rs"
ALBUM = "docs/sequence-depth.zh-CN.md docs/sequence-depth.csv docs/sequence-depth-public.csv benchmarks/sequence/album.py benchmarks/sequence/album.rs benchmarks/sequence/album.inc crates/heif-core/src/depth.rs crates/heif-core/src/depth/sei.rs crates/heif-core/src/item/index.rs crates/heif-core/src/pair.rs crates/heif-core/src/pair/collection.rs crates/heif-core/src/sequence/write/mux.rs crates/heif-core/src/sequence/movie.rs crates/heif-pixels/src/lib.rs crates/heif-core/tests/depth.rs crates/heif-core/tests/pair/relationships.rs crates/heif-core/tests/sequence_writer.rs"
DYNAMIC = "docs/sequence-dynamic.zh-CN.md docs/sequence-dynamic.csv docs/sequence-dynamic-public.csv benchmarks/sequence/dynamic_public.py benchmarks/sequence/dynamic.py benchmarks/sequence/dynamic.rs benchmarks/sequence/reference.cc crates/heif-core/src/sequence/mixed.rs crates/heif-core/src/sequence/composition.rs crates/heif-core/src/sequence/edits.rs crates/heif-core/src/sequence/write.rs crates/heif-core/tests/sequence_writer.rs crates/heif-sequence/src/lib.rs crates/heif-sequence/tests/switch.rs crates/native/sequence_encode_tests.rs"
MULTITRACK = "docs/sequence-tracks.zh-CN.md docs/sequence-tracks.csv benchmarks/sequence/tracks.py benchmarks/sequence/tracks.rs benchmarks/sequence/tracks.inc crates/heif-core/src/sequence/movie.rs crates/heif-core/src/sequence/write/mux.rs crates/heif-core/src/sequence/tracks.rs crates/heif-core/tests/sequence_writer.rs crates/native/sequence_encode_tests.rs"
VISUAL_TRACK = DYNAMIC + " " + MULTITRACK + " " + AVIF_TRACK + " " + HEIC_TRACK + " " + TIMELINE
VISUAL_SEQUENCE = DYNAMIC + " " + MULTITRACK + " " + AVIF_SEQUENCE + " " + HEIC_SEQUENCE + " " + TIMELINE
SEQUENCE_AUX = "docs/sequence-auxiliary.zh-CN.md docs/sequence-auxiliary.csv benchmarks/sequence/auxiliary.py benchmarks/sequence/auxiliary.rs benchmarks/sequence/auxiliary.inc"
SEQUENCE_COMPOSITION = SEQUENCE_AUX + " docs/sequence-open-gop.zh-CN.md docs/sequence-open-gop.csv benchmarks/sequence/open_gop.py benchmarks/sequence/build_diagnostic.py docs/sequence-composition.zh-CN.md docs/sequence-composition.csv docs/sequence-public-cover.csv benchmarks/sequence/composition.py crates/heif-core/src/pair.rs"
SEQUENCE_PROFILES = "docs/sequence-options.zh-CN.md docs/sequence-option-copy.csv docs/sequence-profiles.csv docs/sequence-reordered-vfr.csv docs/sequence-upstream.csv benchmarks/sequence/profiles.py benchmarks/sequence/profile.rs benchmarks/sequence/profile.inc benchmarks/sequence/upstream.sh benchmarks/sequence/upstream.py crates/heif-pixels/src/sequence.rs crates/heif-pixels/tests/sequence.rs crates/heif-core/src/sequence/movie.rs crates/heif-core/tests/sequence/upstream.rs crates/native/sequence_work.rs crates/native/sequence_encode.rs crates/native/sequence_encode_tests.rs crates/heif-avif/src/native/sequence.rs crates/heif-heic/src/sequence.rs crates/heif-avif/src/aom.c crates/heif-heic/src/x265.c"
SEQUENCE_ENCODE = ALBUM + " " + DYNAMIC + " " + MULTITRACK + " " + TIMELINE + " " + SEQUENCE_COMPOSITION + " docs/sequence-encode.zh-CN.md docs/sequence-encode.csv docs/sequence-reencode.csv crates/heif-core/src/sequence/write.rs crates/heif-core/tests/sequence_writer.rs crates/native/sequence_encode.rs crates/native/sequence_encode_tests.rs crates/native/sequence.h crates/heif-avif/src/aom.c crates/heif-avif/src/encoder/mux.rs crates/heif-avif/src/native/sequence/codec.rs crates/heif-avif/src/bridge.c crates/heif-heic/src/x265.c crates/heif-heic/src/encoder/mux.rs benchmarks/sequence/build.sh benchmarks/sequence/interop.py benchmarks/sequence/public.py benchmarks/sequence/reference.cc benchmarks/sequence/codec.rs"
relate("context_set_sequence_timescale track_options_set_timescale context_set_number_of_sequence_repetitions",
       "SequenceEncodingOptions.timescale 指定媒体时基，set_edits 可另设电影时基。plays 包含短末轮或表示无限循环。PlayerExportOptions.max_plays 限制显式展开的总轮数，无限循环必须设上限。P10.21 视觉循环不重复独立音轨，保留原媒体时钟。P10.22 按音视频共同时钟转换编辑边界，保留音频预跳与末包时长", SEQUENCE_ENCODE + " " + PLAYER_EXPORT)
relate("sequence_encoding_options_alloc sequence_encoding_options_copy sequence_encoding_options_release",
       "P10.26 SequenceProfile 默认 v3，copy_from 按共同版本复制且保留目标版本。30 组与原版相同。NCLX 按值持有，Rust 自动释放。缺 C 指针接口", SEQUENCE_PROFILES)
relate("context_add_visual_sequence_track track_encode_sequence_image image_set_duration",
       "两种 SequenceEncoder::push_frame 接收固定布局的原生平面、可选单色 Alpha 和正整数帧时长。finish_into 在 SequenceMuxer 中创建 pict 或 vide 及可选 auxv。push_frame_with_depth 支持独立无损深度平面，set_premultiplied 声明预乘。HEIC 可用 with_b_frames 指定连续 B 帧上限，with_gop 控制开放 GOP、参考 B 帧和偏移版本。SequenceEncoder::export_lossless_for_player 仅重编码连续的可见原生平面，保留透明度。P10.23 按尺寸重启编码器以排除非输出参考图", SEQUENCE_ENCODE + " " + PLAYER_EXPORT)
relate("track_encode_end_of_sequence",
       "SequenceEncoder::finish 和 finish_into 排空 x265 或 libaom，核对每轨输出帧数和显示编号。HEIC 存在重排时按轨写有符号 ctts v1 或无符号 ctts v0 及补偿每轨起点的 elst", SEQUENCE_ENCODE)
relate("raw_sequence_sample_set_data raw_sequence_sample_set_duration track_add_raw_sequence_sample",
       "SequenceWriter::finish_with_descriptions 支持按轨切换。SequenceWriter::push_sample、push_alpha 和 push_depth 写无重排样本。push_sample_at、push_alpha_at 与 push_depth_at 接受解码顺序的 HEVC 和 AV1，按显示编号绑定时长。SequenceConfig::with_dimensions 支持为各描述指定原生宽高。set_ctts_version 选择重排偏移格式。SequenceMuxer::add_uri_track 接收含原始字节和独立时长的 MetadataSample。export_for_player 从颜色、Alpha 与深度的共同同步点复制样本，保留重排依赖。独立 AV1 可按显示顺序复制。P10.23 可调整跨包瓦片边界并按同步点切换尺寸。push_non_output_sample 为 HEVC 解码依赖写 ctts v1 非输出标记。SequenceMuxer::copy_audio_track 保留本地 mp4a 的描述切换、恢复分组和正常速率编辑。copy_audio_clip 对已有播放时间剪辑。SequenceMovie::audio_windows 定位各包的有效区间", SEQUENCE_ENCODE + " " + PLAYER_EXPORT)
relate("track_add_reference_to_track",
       "SequenceWriter::finish_with_depth 自动生成 Alpha 和深度指向主轨的 auxl，set_premultiplied 增加主轨指向 Alpha 的 prem，SequenceMuxer::add_reference 在已有轨道间按 FourCC 和 ID 指定有向引用，保留类型另校验轨道角色", SEQUENCE_ENCODE)
relate("context_add_uri_metadata_sequence_track track_get_urim_sample_entry_uri_of_first_cluster "
       "raw_sequence_sample_alloc raw_sequence_sample_release",
       "SequenceMuxer::add_uri_track 接收借用字节的 MetadataSample 切片并写入 meta/urim，SequenceTrack::entry(1) 返回首个描述及 URI。add_depth_calibration 与 add_depth_calibration_track 用一条 cdsc 关联深度轨，固定及动态标定载荷为项目扩展。set_track_metadata 可独立写入交错辅助信息", CALIBRATION + " " + MULTITRACK + " " + ALBUM + " " + SAMPLE_ANNOTATIONS)
relate("context_has_sequence context_number_of_sequence_tracks context_get_track_ids context_get_track "
       "track_get_id track_get_track_handler_type track_get_image_resolution track_get_sample_entry_type_of_first_cluster",
       "AvifTrack::parse 和 HeicTrack::parse 选取唯一的主 pict 或 vide 轨，HEIC 另保留一条对齐缩略图轨，识别 Alpha 和深度轨，记录音轨 ID，MixedTrack 在独立同步点切换 av01 或 hvc1，sample_dimensions 返回当前样本的宽高，sample_entry 读取当前配置，SequenceMovie::tracks 枚举轨道并保留文件顺序，track 和 parse_track 支持指定 ID，0 选第一条启用的主视觉轨", VISUAL_TRACK)
relate("context_get_sequence_timescale context_get_sequence_duration track_get_timescale",
       "AvifTrack 和 HeicTrack 分开保留电影、轨道和单次媒体时长。HEIC 和 AVIF 的 composition_time 保留 ctts v0/v1 的显示时间。sample_at_pts 查归一化的显示时间对应的物理样本，presentation_duration 和 frame_at_pts 使用 presentation_timescale 精确换算分数剪辑、变速和倒放，pass_frame_timing 支持短末轮。音轨可长于画面", VISUAL_TRACK)
relate("track_get_number_of_repetitions",
       "SequencePlays 表示正反向编辑的总播放次数或无限循环，有限次数包括可能的部分末轮。SequenceDecoder::with_playback 还受调用方上限约束。原版对非循环 elst 返回 0 时 Rust 按一轮处理。公开 AVIF 的 2 轮、11 轮与无限循环和原版一致，FFplay 仅播放第一轮。export_for_player 可将重复样本物理展开为单轮", VISUAL_SEQUENCE + " " + PLAYERS + " " + PLAYER_EXPORT)
relate("track_get_auxiliary_info_type track_get_auxiliary_info_type_urn track_has_alpha_channel",
       "SequenceTrackKind 识别 auxi 的 Alpha 和深度 URN，is_premultiplied 校验 prem 目标，alpha_track 和 depth_track 返回关联轨，未暴露任意 URN。旧式 pict 辅助轨默认拒读，原版只解出颜色。AvifTrack::parse_with_legacy_alpha 通过共享首样本和 auxC 明确用途，保留原始 pict 标识。深度轨单独验证。原版在本组 vide 上不交付 Alpha。P10.21 SequenceDecoder::into_rgba8 按轨关联自动合成，深度与固定或动态标定单独保留，单流预览另验", VISUAL_TRACK + " " + SEQUENCE_AUX + " " + PLAYERS + " " + LEGACY_ALPHA + " " + PLAYER_EXPORT)
relate("track_get_number_of_track_reference_types track_get_track_reference_types "
       "track_get_number_of_track_reference_of_type track_get_references_from_track track_find_referring_tracks",
       "SequenceTrackKind 记录 auxl 指向的主轨 ID，可从主轨取得对应辅助轨，nearest_sync_sample 按显示顺序查找共同同步点，HEIC 各轨可有不同的物理样本顺序。HEIC 的 thumbnail_track 单独索引一条 thmb 轨。prem 只能指向本主轨的 Alpha。SequenceTrack::references 和 targets 返回类型和目标 ID，SequenceMovie::referring_tracks 反查所有来源。旧式 AVIF 兼容入口仅接受单一 auxl 指向主轨且两条轨都与静图共享首样本的布局", VISUAL_TRACK + " " + SEQUENCE_AUX + " " + LEGACY_ALPHA)
relate("track_decode_next_image image_get_duration",
       "heif_sequence::SequenceDecoder 支持同轨跨解码器和跨尺寸切换，SequenceEdit::reverse 控制倒放。两种 SequenceDecoder::with_track 按 ID 选轨，同步解码颜色、Alpha 和深度。SequenceFrame.premultiplied 保留关联状态。HEIC 保留参考帧并逐段排空。24 帧时长和 YUV 与 libheif、FFmpeg 一致。SequenceFrame 提供原位深平面、跨轮连续的整数 PTS 和播放刻度时长，decoder.timescale() 返回对应时基。AVIF 的 SequenceOptions 允许按原始媒体播放、帧并行和段末排空。两种 SequenceCursor 均按显示帧号和时间戳跳转。HEIC 的 550 个公开位置和 36 个自制三轨位置核对目标与后继帧。另验 ctts 重排和 RASL、RADL，118 个位置从目标核对到片尾，原版缺帧的 10 个位置用源平面及 FFmpeg 核对。外部播放器另验 12 份原件和 28 份双轨重封装，按播放时间核对空白与循环。heif_avif::SequenceDecoder::with_legacy_alpha 另验 78 帧及 312 次跳转，旧式 Alpha 与 libavif 和 Chromium 一致", VISUAL_SEQUENCE + " " + SEQUENCE_AUX + " " + PLAYERS + " " + LEGACY_ALPHA)
relate("track_get_next_raw_sequence_sample raw_sequence_sample_get_data raw_sequence_sample_get_data_size "
       "raw_sequence_sample_get_duration",
       "SequenceMovie::samples 按 ID 读取物理样本，包括 meta/urim。HeicTrack::samples 和 AvifTrack::samples 返回 SequenceSample 切片。MixedTrack::decoder_run 借用原始压缩字节并独立索引当前连续描述区间。各视觉轨的压缩字节借用输入。description_index 按 stsc 指向 stsd。dts、decode_duration 保留原始解码时钟，pts 和 duration 给出显示时间与时长，HEIC 另校验 cslg。AVIF 的 decoder_input 单独拼接相邻样本的续接图块，sync_decoder_input 拒绝从续接图块独立起播", VISUAL_TRACK)
INDEX = "crates/heif-core/src/item/index.rs crates/heif-core/tests/items/index.rs"
DIRECTION = "docs/direction-derived.zh-CN.md docs/orientation.csv crates/native/transform.rs crates/native/encode_rgba.rs crates/heif-core/src/pair/collection/transforms.rs crates/heif-core/tests/pair/transforms.rs benchmarks/grid/orientation.py benchmarks/grid/orientation.rs"
DERIVED_AUX = "docs/direction-derived.zh-CN.md docs/nested-aux.csv crates/heif-core/src/item/derived.rs crates/heif-core/src/pair/grid/derived.rs crates/native/alpha_grid.rs crates/native/hdr/mod.rs benchmarks/grid/nested_aux.py benchmarks/grid/nested_aux.rs"
OVERLAY_DERIVED = "docs/auxiliary-graphs.zh-CN.md docs/overlay-derived.csv crates/heif-core/src/pair/grid/overlay.rs crates/heif-core/tests/pair/overlay.rs benchmarks/grid/overlay_derived.rs benchmarks/grid/overlay_derived.py"
OVERLAY_GAMUT = "docs/auxiliary-graphs.zh-CN.md docs/overlay-gamut.csv crates/heif-pixels/src/overlay.rs crates/native/grid/overlay/linear.rs crates/native/grid/overlay/linear_tests.rs crates/native/hdr/overlay.rs benchmarks/grid/gamut.rs benchmarks/grid/gamut.py"
GAIN_CROP = "docs/auxiliary-graphs.zh-CN.md docs/gain-crop.csv crates/native/transform.rs crates/native/hdr/mod.rs crates/native/hdr/rgb10.rs crates/native/hdr/transformed.rs benchmarks/grid/gain_crop.rs benchmarks/grid/gain_crop.py"
AUX_GRAPHS = "docs/auxiliary-graphs.zh-CN.md docs/aux-graphs.csv crates/heif-core/src/item/derived.rs crates/heif-core/src/item/iso.rs crates/heif-core/src/pair/grid/derived.rs crates/heif-core/tests/pair/graphs.rs crates/native/alpha_grid.rs crates/native/hdr/texture.rs benchmarks/grid/nested_aux.py benchmarks/grid/nested_aux.rs"
NESTED_OVERLAY = "docs/direction-derived.zh-CN.md docs/overlay-nested.csv crates/heif-core/src/item/overlay.rs crates/heif-core/src/pair/grid/overlay.rs crates/heif-core/tests/items/overlay.rs crates/native/grid/overlay/tests.rs benchmarks/grid/overlay.py"
OVERLAY = "docs/overlay.zh-CN.md docs/overlay.csv crates/heif-core/src/item/overlay.rs crates/heif-core/src/pair/grid/overlay.rs crates/heif-core/tests/items/overlay.rs crates/heif-core/tests/pair/overlay.rs crates/heif-pixels/src/overlay.rs crates/heif-pixels/src/overlay/tests.rs crates/native/grid/overlay.rs crates/native/grid/overlay/tests.rs benchmarks/grid/overlay.py benchmarks/grid/overlay.rs benchmarks/grid/reference.cc"
DERIVED = "docs/grid-derived.zh-CN.md docs/grid-derived.csv crates/heif-core/src/item/derived.rs crates/heif-core/src/pair/grid/derived.rs crates/heif-core/tests/items/derived.rs crates/heif-core/tests/pair/derived.rs crates/native/grid/derived.rs crates/native/grid/derived/tests.rs benchmarks/grid/derived.py benchmarks/grid/derived.rs benchmarks/grid/planes.rs benchmarks/grid/reference.cc"
GRID_NATIVE = DERIVED + " docs/grid-custom.zh-CN.md docs/grid-writer.csv docs/grid-hdr.csv benchmarks/grid/writer.py benchmarks/grid/writer.rs benchmarks/grid/hdr.py benchmarks/grid/hdr.rs crates/heif-core/src/pair/grid/transform.rs docs/grid-native.zh-CN.md docs/grid-native.csv docs/grid-native-alpha.csv docs/grid-native-official.csv benchmarks/grid/official.py benchmarks/grid/native.py benchmarks/grid/native.rs benchmarks/grid/reference.cc"
GRID_GEOMETRY = "crates/heif-core/src/item/grid.rs crates/heif-core/src/item/grid/aperture.rs crates/heif-core/tests/items/grid.rs"
TILE_READ = GRID_NATIVE + " " + GRID_GEOMETRY + " crates/native/grid/planar.rs benchmarks/grid/photos.py crates/native/grid/access.rs crates/native/grid/chroma.rs crates/native/grid/access/tests.rs docs/grid-official.csv benchmarks/grid/worker.rs benchmarks/grid/reference.cc benchmarks/grid/check.py docs/grid-interop.csv docs/grid.zh-CN.md"
TILE_WRITE = GRID_NATIVE + " crates/native/grid_encode/planar.rs crates/heif-core/src/pair/grid.rs crates/heif-core/tests/pair/grid.rs crates/native/grid_encode.rs crates/native/grid_encode/tests.rs crates/native/grid_builder.rs crates/heif-pixels/src/i420.rs benchmarks/grid/libavif.py benchmarks/grid/libavif.c docs/grid-libavif.csv benchmarks/grid/worker.rs benchmarks/grid/reference.cc benchmarks/grid/check.py docs/grid-interop.csv docs/grid.zh-CN.md"
BACKGROUND = "crates/heif-pixels/src/alpha/background.rs crates/heif-pixels/src/alpha/background/native.rs benchmarks/alpha/background.py benchmarks/alpha/background.cc benchmarks/alpha/background.rs docs/alpha-background.csv docs/background.zh-CN.md"
GRID_INDEX = "crates/heif-core/src/item/grid.rs crates/heif-core/tests/items/grid.rs"
AVIF_GAIN = "crates/heif-avif/src/lib.rs crates/heif-avif/tests/gain.rs benchmarks/avif-gain/run.py benchmarks/avif-gain/seine.py docs/avif-gain.zh-CN.md"
GRID = AVIF_GAIN + " " + GRID_INDEX + " crates/native/grid/mod.rs crates/heif-heic/tests/grid.rs"
GAIN_INDEX = "crates/heif-core/src/item/gain.rs crates/heif-core/tests/items/gain.rs"
ISO_INDEX = AVIF_GAIN + " crates/heif-core/src/item/iso.rs crates/heif-core/tests/items/iso.rs"
ISO_MUX = AVIF_GAIN + " crates/heif-core/src/pair/gain.rs crates/heif-core/tests/pair/gain.rs docs/heic-gain-encode.zh-CN.md"
ISO_FILE = ISO_MUX + " crates/native/gain_encode.rs crates/heif-heic/tests/encode_gain.rs"
ISO_INTEROP = ISO_FILE + " benchmarks/heic-gain/reference.cc benchmarks/heic-gain/run.py"
APPLE_HDR = GAIN_INDEX + " crates/native/hdr/mod.rs crates/heif-heic/tests/hdr.rs"
HUAWEI_HDR = ("crates/heif-core/src/item/diagnostics.rs crates/heif-core/src/item/index/huawei.rs "
              "crates/native/hdr/huawei.rs crates/heif-heic/tests/huawei.rs")
HDR = APPLE_HDR + " " + HUAWEI_HDR + " " + ISO_INDEX + " crates/native/hdr/rgb.rs benchmarks/heic-iso/check-reference.py"
HDR_DISPLAY = "crates/native/hdr/display.rs crates/native/hdr/precise.rs crates/heif-heic/tests/hdr/display.rs"
HDR_FAST = ("crates/native/hdr/avx2.rs crates/native/hdr/fractional.rs "
            "crates/native/hdr/avx2/tests.rs docs/heic-bt2020.zh-CN.md "
            "crates/native/hdr/neon.rs crates/native/hdr/neon/fractional.rs "
            "crates/native/hdr/neon/tests.rs crates/native/hdr/rgb/vector.rs "
            "crates/native/hdr/rgb/vector/avx2.rs crates/native/hdr/rgb/vector/neon.rs "
            "crates/native/hdr/rgb/vector/tests.rs crates/native/hdr/rgb/rows.rs "
            "crates/native/grid/rotate.rs crates/heif-pixels/src/color/neon.rs "
            "benchmarks/heic-iso/native.py benchmarks/heic-iso/test_native.py "
            "docs/heic-neon.zh-CN.md crates/native/hdr/applied.rs "
            "crates/native/hdr/applied/avx2.rs crates/native/hdr/applied/neon.rs "
            "benchmarks/heic-iso/variants.py benchmarks/heic-iso/test_variants.py docs/heic-iso-advanced.zh-CN.md "
            "benchmarks/heic-iso/fixtures/hdr10.py benchmarks/heic-iso/fixtures/seine.py docs/heic-iso10.zh-CN.md")
ICC_INPUT = "crates/native/hdr/icc.rs crates/native/hdr/icc/lut.rs crates/native/hdr/icc/render.rs crates/heif-heic/tests/hdr/display.rs benchmarks/heic-iso/fixtures/icc.py docs/heic-icc.zh-CN.md"
HDR_SIGNAL = "crates/native/hdr/output.rs crates/native/hdr/output/avx2.rs crates/native/hdr/output/neon.rs crates/heif-heic/tests/transfer.rs benchmarks/heic-iso/check-reference.py docs/heic-icc.zh-CN.md"
HDR_FILE = "crates/heif-heic/src/encoder.rs crates/native/hdr_encode.rs crates/heif-heic/src/encoder/mux.rs crates/heif-heic/src/x265.c crates/heif-core/src/single.rs crates/heif-heic/tests/encode_hdr.rs docs/heic-icc.zh-CN.md"
HDR_METADATA = ("crates/heif-core/src/item/hdr.rs crates/heif-core/tests/items/hdr.rs "
                "benchmarks/heic-iso/metadata/read.rs benchmarks/heic-iso/metadata/reference.cc "
                "benchmarks/heic-iso/metadata/check.py")
OPPO_HDR = ("crates/heif-core/src/item/embedded.rs crates/heif-core/tests/items/embedded.rs "
            "crates/native/hdr/oppo.rs benchmarks/heic-iso/reference.cc")
ALPHA_REFERENCE = ("tools/compatibility/alpha.rs tools/compatibility/alpha.c docs/p7-alpha.zh-CN.md "
                   "crates/heif-pixels/src/alpha.rs benchmarks/alpha/run.py benchmarks/alpha/check.rs "
                   "benchmarks/alpha/reference.cc docs/alpha-depth.csv docs/alpha-depth.zh-CN.md")
GAIN_ALPHA = ("crates/native/gain_encode.rs crates/native/gain_encode/tests.rs crates/native/alpha_grid.rs "
              "crates/native/hdr/alpha.rs crates/heif-heic/tests/hdr/alpha.rs crates/heif-core/src/pair/gain.rs "
              "benchmarks/alpha/gain.py benchmarks/alpha/gain.rs docs/gain-alpha.zh-CN.md docs/gain-alpha.csv")
ALPHA_BENCH = "benchmarks/libheif/p7.py docs/alpha-full.zh-CN.md"
OWNED_ALPHA = "tools/compatibility/owned_alpha.rs docs/owned-alpha.zh-CN.md"
MULTI_REFERENCE = "tools/compatibility/multi_image.rs tools/compatibility/multi_image.c docs/p7-relationships.zh-CN.md"
COLLECTION = ("crates/heif-core/src/pair/collection.rs crates/heif-core/tests/pair/collection.rs "
              "docs/p7-collections.zh-CN.md tools/compatibility/alpha.rs tools/compatibility/alpha.c")
RELATIONSHIPS = ("crates/heif-core/src/pair/collection.rs crates/heif-core/src/pair/collection/import.rs "
                 "crates/heif-core/tests/pair/relationships.rs " + MULTI_REFERENCE)
AUXILIARIES = INDEX + " crates/heif-core/src/item.rs crates/native/rgba.rs " + MULTI_REFERENCE
RGBA = ("crates/native/rgba.rs crates/heif-pixels/src/color/rgba.rs crates/heif-pixels/src/color/rgba/tests.rs "
        "crates/heif-pixels/src/color/wide.rs " + ALPHA_REFERENCE)
ALPHA = "crates/native/encode_rgba.rs crates/heif-core/src/pair.rs crates/heif-pixels/src/encode.rs " + ALPHA_REFERENCE
REGION = "crates/heif-pixels/src/region.rs crates/heif-pixels/tests/region.rs"
DECODE = "crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs"
ENCODE = "crates/heif-avif/src/encoder.rs crates/heif-heic/src/encoder.rs"
WIDE = "docs/p6-encode12-wide.zh-CN.md"

relate("context_read_from_memory_without_copy context_get_primary_image_ID context_get_primary_image_handle "
       "image_handle_get_item_id image_handle_is_primary_image",
       "ImageIndex 借用输入，primary_id 返回主图 ID，primary 解析独立编码项，grid 解析单层网格。"
       "PrimaryImage::parse 可区分两类主图，DerivedImage::parse 与 ImageIndex::derived_image 另解析不透明嵌套 Grid 和 iden。HEIC 和 AVIF 动画可单独读取透明或派生图封面，set_encoded_cover 保留压缩图像和引用。未提供 C 上下文或句柄", INDEX + " " + GRID_INDEX + " " + DERIVED + " " + SEQUENCE_COMPOSITION)
relate("context_get_number_of_items context_get_list_of_item_IDs item_get_item_type item_is_item_hidden",
       "ImageIndex::items 按 ID 列出图像和非图像项目，item 可查类型和隐藏标记，限 infe v2/v3", INDEX)
relate("context_add_item",
       "ImageCollection::append 追加同编码标准单图，replace 替换图片及其属性并保留 ID 和有效引用。"
       "mux_iso_gain_map 可写专用 tmap，缺任意类型的添加接口", RELATIONSHIPS + " " + ISO_MUX)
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
       "ImageCollection::set_primary 可选择带辅助图的顶层图，写出时按新主图设置 pitm 和 ftyp。SequenceEncoder::set_cover 可提前设置独立不透明主图",
       INDEX + " " + RELATIONSHIPS + " " + SEQUENCE_COMPOSITION)
relate("context_get_item_references",
       "ImageIndex::references 按文件顺序遍历 iref，保留重复目标。iso_gain_map 按 dimg 目标顺序解析 "
       "ISO 21496-1 的 tmap 输入。IsoGainMapDiagnostics::inspect 只读诊断非图像 MIME 辅助引用、零分母和 "
       "HDR Vivid 块边界。vivid_layout 核对关联和重复曲线，HuaweiGainMap::parse 隔离异常配置。未实现 C 引用数组",
       INDEX + " " + ISO_INDEX + " " + HUAWEI_HDR)
relate("context_add_item_reference context_add_item_references",
       "ImageCollection::from_file 可重新打开限定布局的集合。set_thumbnail、set_alpha、set_depth 和 detach "
       "编辑 thmb、auxl 及反向 prem，集合每条引用限一个目标。mux_iso_gain_map_grid 另写 Grid 的图块列表和 "
       "tmap 的双目标 dimg，缺通用多目标编辑", RELATIONSHIPS + " " + ISO_MUX)
relate("image_handle_has_depth_image image_handle_get_number_of_depth_images image_handle_get_list_of_depth_image_IDs "
       "image_handle_get_depth_image_handle",
       "ImageIndex::depth_image_id 识别 HEVC 和 MPEG-B 深度类型，每张父图至多一张。"
       "decode_depth 按父图 ID 解码原生深度平面，按自身属性顺序执行旋转、裁剪和镜像，尺寸和位深可不同，ImageIndex::depth_representation 可读取深度表示，缺 C 句柄", AUXILIARIES + " " + ALBUM)
relate("image_handle_get_depth_image_representation_info depth_representation_info_free",
       "ImageIndex::depth_representation 按父图 ID 查询 SEI 177。DepthRepresentation 持有非线性模型，自动释放。linear_disparity_code 按 H.265 G-10 还原均匀视差。缺同名 C ABI", ALBUM + " " + CALIBRATION)
relate("image_handle_has_camera_intrinsic_matrix image_handle_get_camera_intrinsic_matrix "
       "item_get_property_camera_intrinsic_matrix property_camera_intrinsic_matrix_get_focal_length "
       "property_camera_intrinsic_matrix_get_principal_point property_camera_intrinsic_matrix_get_skew "
       "property_camera_intrinsic_matrix_alloc property_camera_intrinsic_matrix_release "
       "property_camera_intrinsic_matrix_set_simple property_camera_intrinsic_matrix_set_full item_add_property_camera_intrinsic_matrix",
       "ImageIndex::camera_intrinsics 返回原始 cmin。CameraIntrinsics::pixel_matrix 换算像素，set_camera_intrinsics 写简单或完整内参。camera_projection 按属性顺序处理裁剪、镜像和旋转，返回完整显示矩阵。缺 C 句柄", ALBUM + " " + CALIBRATION)
relate("image_handle_has_camera_extrinsic_matrix image_handle_get_camera_extrinsic_matrix "
       "camera_extrinsic_matrix_release camera_extrinsic_matrix_get_rotation_matrix "
       "item_get_property_camera_extrinsic_matrix property_camera_extrinsic_matrix_release "
       "property_camera_extrinsic_matrix_get_rotation_matrix property_camera_extrinsic_matrix_get_position_vector "
       "property_camera_extrinsic_matrix_get_world_coordinate_system_id",
       "P10.24 ImageIndex::camera_extrinsics 返回可选的 CameraExtrinsics。cmex v0 保存各轴位置、四元数精度和世界坐标系编号，rotation_matrix 返回行主序矩阵，Rust 自动释放。缺同名 C ABI", CALIBRATION)
relate("image_handle_get_number_of_auxiliary_images image_handle_get_list_of_auxiliary_image_IDs",
       "ImageIndex::auxiliary_images 枚举全部 auxl。可按 alpha_image_id 或 depth_image_id 排除一种，"
       "other_auxiliary_images 同时排除两者。缺通用 C 过滤参数", AUXILIARIES)
relate("image_handle_get_auxiliary_image_handle image_handle_get_auxiliary_type",
       "ImageIndex::auxiliary_type 借用 auxC 类型，不含终止符和子类型。decode_item_planar 可按辅助图 ID "
       "解码受支持的图片。apple_gain_map 按类型定位 Apple 增益图，decode_gain_map 返回显示方向的 Y8。"
       "缺通用句柄和子类型解释", AUXILIARIES + " " + APPLE_HDR)
relate("image_handle_get_metadata image_handle_get_metadata_content_type",
       "ImageIndex::apple_gain_map 读取关联的未压缩 XMP 中的 HDRGainMapHeadroom，缺通用内容类型查询和元数据导出",
       GAIN_INDEX)
relate("image_handle_has_alpha_channel image_handle_is_premultiplied_alpha image_is_premultiplied_alpha",
       "ImageIndex::alpha_image_id 从多辅助图中识别 Alpha 并核对反向 prem。decode_planar_with_alpha 要求"
       "同编码、同尺寸、位深独立的 8/10/12 位单色 Alpha。decode_rgba 和 decode_wide_rgba 在缺失时补全不透明值。heic_alpha_grid 和 avif_alpha_grid 识别独立和分块的 Alpha",
       GAIN_ALPHA + " " + RGBA + " " + INDEX + " " + MULTI_REFERENCE)
relate("image_set_premultiplied_alpha",
       "encode_rgba_with_options 和 encode_planar_with_alpha 按 AlphaOptions.premultiplied 写入 prem。"
       "ImageCollection::set_alpha 可修改此标记。标记不更改像素。RgbaImage::convert_alpha 和 WideImage::convert_alpha 可显式转换样本。"
       "encode_iso_gain_map_with_alpha 选择 AlphaMode::Premultiplied 时先对直通底图做编码域预乘，再写入 prem",
       GAIN_ALPHA + " " + ALPHA + " " + RELATIONSHIPS)
relate("image_handle_get_ispe_width image_handle_get_ispe_height",
       "PrimaryItem 和 ImageIndex::resolve 可读取独立图像的属性和数据。Grid 可查画布 ispe、NCLX 和图块，"
       "连续区间可借用，缺通用项目读取", "crates/heif-core/src/item.rs " + INDEX + " " + GRID_INDEX)
relate("item_get_item_data",
       "PrimaryItem 和 ImageIndex::resolve 读取独立图像载荷，Grid 可读图块，连续区间可借用。"
       "P10.25 text_item_with_limit 按 MIME 编码解压图注，缺通用项目读取",
       "crates/heif-core/src/item.rs " + INDEX + " " + GRID_INDEX + " " + ITEM_ANNOTATIONS + ANNOTATION_UPDATES)
relate("image_handle_get_nclx_color_profile",
       "PrimaryItem 和 Grid 可读取 NCLX。HdrPrimaries::from_grid 识别原色 1、12 和 9，"
       "HdrPrimaries::from_tmap 单独读取备用原色。若指定的原色与 ICC 冲突则报错。缺通用图像句柄接口",
       "crates/heif-core/src/item.rs " + GRID_INDEX + " " + HDR_DISPLAY + " crates/heif-core/src/item/iso.rs")
relate("image_handle_get_raw_color_profile_size image_handle_get_raw_color_profile",
       "Grid::icc_profile 可借用网格主图或网格增益图的 ICC 字节，可取其长度。"
       "IsoGainMap::alternate_icc_profile 保留 tmap 配置。HdrPrimaries::from_grid 识别三种矩阵原色和逐通道曲线。decode_icc_bt2020_with_threads 可另用 A2B0 表渲染主图。缺通用图像句柄的 ICC 接口",
       GRID_INDEX + " " + GAIN_INDEX + " " + HDR_DISPLAY + " crates/heif-core/src/item/iso.rs " + ICC_INPUT)
relate("image_handle_has_content_light_level image_handle_get_content_light_level",
       "ImageIndex::hdr_metadata 按项目 ID 读取直接关联的 clli。ContentLightLevel 区分缺失与全零字段，"
       "未附加到解码图像", HDR_METADATA)
relate("image_handle_has_mastering_display_colour_volume image_handle_get_mastering_display_colour_volume",
       "ImageIndex::hdr_metadata 按项目 ID 读取直接关联的 mdcv，保留原色次序及原始整数，"
       "未附加到解码图像", HDR_METADATA)
relate("mastering_display_colour_volume_decode",
       "MasteringDisplayColourVolume::decode 逐字段换算色度坐标与亮度，超出范围的值归零。"
       "65,536 组输入与上游对照一致，未提供 C ABI", HDR_METADATA)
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
       "FileType::new 能独立生成品牌。ImageCollection 切换主图后写出对应品牌，ISO 增益图另写 tmap 兼容品牌，不能任意指定品牌",
       "crates/heif-core/src/file_type.rs " + RELATIONSHIPS + " " + ISO_MUX)
relate("item_get_property_transform_crop_borders",
       "独立 HEIC 与 AVIF 按 coded_transforms 给出的关联位置应用 clap。独立增益图也按显示顺序应用裁剪。两种格式的网格与子图块按属性顺序执行 clap，grid_crop 返回与画布相交的整数矩形", GAIN_CROP + " " + DIRECTION + " crates/heif-heic/src/aperture.rs crates/native/transform.rs crates/heif-avif/tests/transform.rs " + GRID + " " + TILE_READ)
relate("item_get_transformation_properties item_get_property_transform_rotation_ccw item_get_property_transform_mirror",
       "Grid::orientation 和 Grid::tile_orientation 分别记录主图和子图块的 irot、imir。crop_index 标记裁剪的执行顺序。HEIC 与 AVIF Grid 主图、Apple 增益图和 ISO 21496-1 增益图"
       "各自应用方向变换。独立 HEIC 与 AVIF 主图和 Alpha 可由 coded_transforms 分别取得变换顺序。缺通用变换属性查询", DIRECTION + " crates/native/transform.rs crates/heif-avif/tests/transform.rs " + GRID + " " + TILE_READ + " " + HDR)
relate("image_handle_get_image_tiling image_handle_get_grid_image_tile_id",
       "ImageIndex::grid 读取未变换的主图行列数、画布尺寸和按 dimg 排列的图块 ID。iso_primary_grid 将独立 av01 底图作为单块画布读取。"
       "apple_gain_map 和 iso_gain_map 可读取网格增益图的布局。GridDecoder::tiling 与 tile_id 支持显示及编码坐标，"
       "GridTiling::visible_size 另给出主图裁剪后的尺寸。visible_rect 和 visible_crop 分别给出画布和图块坐标。异布局 Alpha 的独立可解码单位为整图。DerivedDecoder::item_tiling 和 item_tile_id 查询多层布局与直接输入，iden 有一个图块且无 Grid 图块 ID",
       GRID_INDEX + " " + GAIN_INDEX + " " + ISO_INDEX + " " + TILE_READ)
relate("image_handle_decode_image_tile",
       "GridDecoder::decode_tile 返回独立图块，decode_visible_tile 另裁去边缘填充。有 Alpha 时使用 decode_tile_rgba 或 decode_tile_wide。"
       "decode_tile_planar 和 decode_visible_tile_planar 保留原生位深，另有带 Alpha 的入口。对子图块应用自身变换，主图 clap 只裁剪可见部分。DerivedDecoder::decode_item_tile_planar 和 decode_item_visible_tile_planar 支持不透明多层图的可达输入，缺任意图像项", TILE_READ)
relate("image_get_colorspace image_get_chroma_format image_get_width image_get_height image_has_channel "
       "image_get_plane_readonly image_get_plane_readonly2",
       "PlaneView 可在回调内借用可见行并查询各平面尺寸，with_decoded_alpha_planes 同时借用颜色和单色 Alpha。"
       "10/12 位按本机字节序读取，缺通用通道视图",
       "crates/heif-pixels/src/lib.rs " + DECODE + " docs/p6-12bit.zh-CN.md " + RGBA)
relate("context_add_overlay_image",
       "mux_overlay 按 OverlayLayer 顺序放置已编码 HEIC 或 AVIF 与可选独立 Alpha，支持重复 ID、带符号偏移、RGBA16 背景与有序画布变换。mux_overlay_graph 另支持 2–3 层，每个画布限 1–5 次放置。OverlayItem::Derived 可放置不透明 Grid 或 iden。缺 C 上下文内的增量创建", OVERLAY_DERIVED + " " + NESTED_OVERLAY + " " + OVERLAY)
relate("decode_image", "HEIC 和 AVIF 的 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 支持 RGB8、宽通道 RGB(A)、"
       "连续或借用平面。decode_planar_into 复用输出。单张异位深单色 Alpha 支持 decode_planar_with_alpha、decode_planar_with_native_alpha_into、"
       "decode_planar_with_alpha_into 和 decode_wide_rgba，decode_rgba 限 8 位底图。"
       "交错 RGBA 默认 AlphaPrecision::Preserve。decode_rgba_with_precision 和 decode_wide_rgba_with_precision 可选 AlphaPrecision::Libheif 复现原版量化。"
       "独立 HEIC 与 AVIF 的交错及平面输出支持有序裁剪与方向，HEIC 和 AVIF 网格均可独立解析 Alpha。两种格式的 decode_iso_hdr_rgba_with_options 解码直通与预乘 HDR 为线性 RGBA16。decode_iso_hdr_rgba_libavif 可按 libavif 的 YUV 缩放和 SDR 白截幅约定合成限定的 PQ 文件。支持按 ID 解码 RGBA、带 Alpha 原生平面及独立深度图。另支持无 Alpha HEIC Grid 主图和 AVIF Grid 主图的 RGB8、decode_wide_with_threads 宽通道 RGB(A)、"
       "HEIC 的 Apple 增益图 Y8。两种格式的 ISO 21496-1 的 decode_iso_gain_map、decode_iso_gain_map_rgb、decode_iso_hdr、"
       "可指定显示亮度余量和输出原色的 decode_iso_hdr_with_options 支持三通道同比非整数缩放、8/10 位 PQ 和 10 位 BT.2020 HLG 反向映射和备用原色增益。另支持 ICC 主图转换和 PQ、HLG RGB10 输出。"
       "华为异常样本的 decode_huawei_gain_map、需外部曲线的 decode_huawei_hdr、Apple 的 decode_hdr、decode_hdr_rgba 和可选的 OPPO 私有接口 decode_oppo_gain_map、decode_oppo_hdr "
       "均为 Rust 扩展。OverlayDecoder 支持最多 3 层 iovl，默认输出不透明 RGB，平面为 G、B、R。compose 按 SourceOver 保留背景透明度。compose_linear 将每个图层转换到指定的 D65 原色并输出线性 RGBA16。DerivedDecoder 支持不透明多层网格与 iden 的逐层变换，整图解码入口另支持多层独立 Alpha 与 ISO 增益图。增益图支持独立有序裁剪。网格的 decode_planar、decode_planar_with_alpha 与借用和复用接口支持有序变换。GridDecoder::decode_rgb_like_libheif 和 decode_wide_like_libheif 支持 8/10/12 位整图跨块插值。AlphaImage::composite_libheif 另支持限定源的背景合成。缺通用解码选项",
       OVERLAY_GAMUT + " " + AUX_GRAPHS + " " + GAIN_CROP + " " + DIRECTION + " " + DERIVED_AUX + " " + NESTED_OVERLAY + " " + OVERLAY + " " + TILE_READ + " " + BACKGROUND + " " + GAIN_ALPHA + " " + DECODE + " " + RGBA + " " + MULTI_REFERENCE + " crates/heif-avif/src/alpha_grid.rs crates/heif-avif/tests/alpha_gain.rs crates/native/hdr/alpha.rs benchmarks/avif-gain/alpha-hdr.py docs/alpha-hdr.csv docs/avif-alpha.csv benchmarks/avif-gain/alpha-libavif.py crates/native/hdr/libavif.rs crates/heif-avif/src/gain_scale.rs benchmarks/avif-gain/transparent.py benchmarks/avif-gain/stages.py docs/avif-hdr.zh-CN.md docs/avif-hdr.csv docs/avif-hdr-stages.csv docs/avif-hdr-compat.csv crates/native/transform.rs crates/heif-avif/tests/transform.rs docs/avif-official.csv benchmarks/avif-gain/official.py docs/avif-alpha-precision.csv benchmarks/libheif/test_p6.py docs/p6-buffers.zh-CN.md "
       "docs/p6-12bit.zh-CN.md " + WIDE + " " + OWNED_ALPHA + " " + ALPHA_BENCH + " " + GRID + " " + HDR + " " + OPPO_HDR + " " + HDR_DISPLAY + " " + HDR_FAST + " " + ICC_INPUT + " " + HDR_SIGNAL)
relate("context_set_max_decoding_threads context_get_max_decoding_threads",
       "HEIC Grid 主图和 AVIF 网格的 RGB8 用 decode_with_threads，宽通道用 decode_wide_with_threads，逐次设置 1–64 个线程的图块并发预算，"
       "HDR 合成用 decode_hdr_with_threads、decode_iso_hdr_with_threads、decode_huawei_hdr_with_threads 或可选的 decode_oppo_hdr_with_threads。"
       "decode_iso_hdr_with_options 与 decode_iso_hdr_rgba_with_options 使用 IsoHdrOptions.threads。独立编码图片的线程参数控制后端。"
       "缺上下文级查询与设置",
       DECODE + " " + GRID + " " + HDR + " " + OPPO_HDR + " " + HDR_DISPLAY + " " + HDR_FAST)
relate("image_create image_add_plane image_add_plane_safe",
       "PlanarImage::from_planes 按字节步长导入单色或 YUV 数据，输出紧排，缺通用 C 分配器、逐通道分配与上下文预算",
       REGION + " crates/heif-pixels/src/lib.rs docs/p6-buffers.zh-CN.md")
relate("image_get_plane image_get_plane2",
       "decode_planar_into 写入紧排切片，PlaneView::copy_to_planes 支持逐平面字节步长，"
       "decode_planar_with_alpha_into 分别复用颜色和 Alpha 切片，容量不足时均保持原样。"
       "10/12 位输出采用小端字，未提供可变 C 通道指针",
       DECODE + " " + REGION + " docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md " + RGBA)
relate("image_get_bits_per_pixel image_get_bits_per_pixel_range",
       "Format 区分 8/10/12 位和存储字节数。WideImage.bit_depth 表示 16 位字中的有效位数。默认宽字 RGBA 取 10、底图和 Alpha 位深的最大值，兼容模式取 10 和底图位深的最大值。缺通用按通道查询",
       "crates/heif-pixels/src/lib.rs crates/heif-pixels/src/color/wide.rs docs/p6-12bit.zh-CN.md docs/alpha-depth.zh-CN.md " + WIDE)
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
relate("orientation_concat",
       "GridTransform::concat_orientation 按顺序组合 Exif 方向，验证 64 个有效组合及 36 个越界组合。from_exif_orientation 转为有序 irot 和 imir。仅 Rust 接口", TILE_WRITE)
relate("context_encode_grid context_add_grid_image context_add_image_tile",
       "encode_iso_gain_map 与 encode_iso_gain_map_with_alpha 支持 HEIC 和 AVIF SDR 主图分块。mux_iso_gain_map_grid 及 mux_iso_gain_map_grid_with_alpha 一次接收按行排列的已编码图块，"
       "普通网格用 encode_grid、encode_grid_rgba 或 GridEncoder::add_tile 按坐标提交。encode_grid_planar 与 encode_grid_planar_with_alpha 写入原生 YUV。GridEncoder::add_planar_tile 与 add_planar_tile_with_alpha 逐块写入原生平面。finish_with_transforms 写入有序裁剪和方向。mux_grid_with_transforms 与 mux_iso_gain_map_grid_with_transforms 可复用编码包。"
       "mux_derived 通过有序引用写入不透明嵌套 Grid 和 iden，mux_derived_with_auxiliaries 另支持根级独立 Alpha 与 ISO 增益图。mux_derived_with_graphs 让主图和两种辅助图各自使用独立的多层网格。未提供 C 上下文中的增量修改", AUX_GRAPHS + " " + DERIVED_AUX + " " + ISO_INTEROP + " " + GAIN_ALPHA + " " + TILE_WRITE)
relate("context_encode_image",
       "encode_with_orientation 支持 Exif 1–8。encode_with_transforms、encode_rgba_with_transforms 和原生平面接口按顺序写入裁剪和方向，mux_image_with_transforms 复用压缩数据。"
       "HEIC 和 AVIF 支持 RGB8 及 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 原生平面。"
       "encode_rgba_with_options 和 encode_planar_with_alpha 分别为 RGBA8 和全范围 1/13/6 原生平面写入同编码、"
       "同尺寸单色 Alpha。encode_planar_with_alpha_depth 另支持异位深。仅 HEIC 不透明平面支持 encode_planar_in_place，校验通过后消耗输入样本。encode_hdr_with_threads 可将线性 RGB16 编为有限范围 BT.2020 PQ 或 HLG 10 位 4:2:0 HEIC 或 AVIF 单图。"
       "encode_iso_gain_map 可写带正向或反向增益图的 HEIC 或 AVIF，encode_iso_gain_map_with_alpha 另支持直通与预乘的独立无损 Alpha。derive_iso_gain_map 可生成正向增益图",
       DIRECTION + " " + GAIN_ALPHA + " " + ENCODE + " " + ALPHA + " docs/p6-native.zh-CN.md docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md " + WIDE
       + " " + ALPHA_BENCH + " " + HDR_FILE + " " + HDR_SIGNAL + " " + ISO_INTEROP)
relate("encoder_set_lossy_quality",
       "HEIC 和 AVIF 的 RGB8、RGBA8 及 8/10/12 位单色、4:2:0、4:2:2 和 4:4:4 原生平面支持质量参数 0–100，"
       "AlphaOptions 可分别设置颜色与 Alpha 质量，HEIC 的独立质量是 Rust 扩展。IsoEncodeOptions 分开指定主图和增益图质量",
       ENCODE + " " + ALPHA + " docs/p6-native.zh-CN.md " + WIDE + " " + ISO_FILE)
relate("encoder_set_lossless", "encode_lossless 保留 RGB8，EncodeMode::Lossless 保留 RGBA8 或 8/10/12 位单色、"
       "4:2:0、4:2:2 和 4:4:4 原生样本。AlphaOptions 可分别选择颜色与 Alpha 的无损模式。"
       "IsoEncodeOptions 允许主图或增益图独立无损编码，HDR 主图保留转换后的 YUV",
       ENCODE + " " + ALPHA + " docs/p6-encode.zh-CN.md docs/p6-native.zh-CN.md " + WIDE + " " + ISO_FILE)
relate("image_set_nclx_color_profile", "8/10/12 位原生平面编码写全范围 1/13/6，RGB8 无损写 1/13/0。"
       "IsoEncodeOptions.alternate 指定 tmap 备用 NCLX，缺通用颜色配置",
       "crates/heif-core/src/single.rs " + ISO_FILE)
relate("context_write",
       "mux_images 封装同编码混排单图，ImageCollection::write 可写出带缩略图、Alpha 和深度图的 AVIF 或 HEIC "
       "内存文件。mux_iso_gain_map 与 mux_iso_gain_map_grid 生成带 tmap 的 HEIC 或 AVIF，未提供通用写回调",
       "crates/heif-core/src/single.rs crates/heif-core/src/pair.rs " + RELATIONSHIPS + " " + ISO_MUX)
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
        marker = "实验头文件中无导出标记" if group == "experimental" else "插件外部变量，常规构建未导出"
        note = f"{marker}。{note}" if evidence else marker
    elif kind == "实验函数":
        note = "需单独启用实验接口并对照"
    elif kind not in ("C 函数", "C 数据"):
        if group == "experimental":
            note = "单列实验头文件，未进入常规 C ABI 布局对照"
        else:
            # P12 uses the installed upstream headers for both providers.
            # Keep declaration checks distinct from per-entry behavioral tests.
            evidence = "benchmarks/c-api/abi.py benchmarks/c-api/check.sh"
            if kind == "C 宏":
                note = "P12 复用原版头文件并逐个检查宏可见性。构建路径和宏展开后的各分支另验。"
            else:
                evidence += " docs/c-abi-layout.csv"
                if kind in ("C 枚举", "C 枚举值", "C 别名"):
                    note = "P12 核对原版常量值或整数类型宽度与对齐。每个取值的运行效果按具体 API 另计。"
                elif kind == "C 回调":
                    note = "P12 核对回调槽位、大小和对齐。插件回调的实际调用范围见客户端记录。"
                    evidence += " crates/heif-capi/src/layout.rs benchmarks/c-api/plugins.c docs/c-plugins.csv"
                else:
                    note = "P12 核对原版完整结构与字段布局或不透明句柄的指针大小。生命周期按调用接口另计。"
                    evidence += " crates/heif-capi/src/layout.rs"
            return Row(kind, group, name, detail, "部分实现", "局部验证", note, evidence, stage(group, name), source)
    return Row(kind, group, name, detail, "未实现", "未验证", note, evidence, stage(group, name), source)


def feature_rows(data):
    """Build the historical inventory. The current assessment is applied after review."""
    table = ROOT / "tools/compatibility/features-p23.tsv"
    for line in table.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        group, name, detail, impl, check, gap, evidence, phase, path, phrase = line.split("\t")
        if path.startswith("heif_"):
            path = API + path + ".h"
        yield Row("功能", group, name, detail, impl, check, gap, evidence, phase,
                  anchor(data, path, phrase))
