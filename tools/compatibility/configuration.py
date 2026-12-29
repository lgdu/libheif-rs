# SPDX-License-Identifier: LGPL-3.0-or-later
"""Build switches, runtime fields, encoder parameters and codec capabilities."""
import json
import re
import shlex

from catalog import (AVIF_SEQUENCE, SEQUENCE_ENCODE, SEQUENCE_PROFILES, VISUAL_SEQUENCE, OVERLAY_DERIVED, OVERLAY_GAMUT, AUX_GRAPHS, GAIN_CROP, DIRECTION, DERIVED_AUX, NESTED_OVERLAY, OVERLAY, TILE_READ, TILE_WRITE, BACKGROUND, AVIF_GAIN, HDR_FILE, HDR_SIGNAL, ICC_INPUT, ALPHA, ALPHA_BENCH, GAIN_ALPHA, GAIN_INDEX, GRID, GRID_INDEX, HDR, ISO_INDEX, ISO_FILE, ISO_INTEROP, ISO_MUX, MULTI_REFERENCE,
                     OPPO_HDR, OWNED_ALPHA, RELATIONSHIPS, RGBA, WIDE, Row, anchor, compact, loc, phase_for)


def option_field(group, owner, name, text, origin):
    item = "crates/heif-core/src/item.rs"
    fixed = {
        "max_number_of_file_brands": ("MAX_BRANDS = 1024", "crates/heif-core/src/file_type.rs"),
        "max_iloc_extents_per_item": ("MAX_EXTENTS = 32", item),
        "max_image_size_pixels": ("MAX_PIXELS = 142606336", "crates/heif-pixels/src/lib.rs"),
    }
    note, evidence = "缺少可配置字段及其默认值语义", ""
    check = "未验证"
    if name in fixed:
        note, evidence = fixed[name]
        note += "，不可按上下文配置"
        check = "仅源码核对"
    if owner == "heif_security_limits" and name in ("max_items", "max_children_per_box"):
        note = ("MAX_ITEMS = 1000。集合读写和追加共用图像项上限，含缩略图和辅助图" if name == "max_items" else
                "ipco 限 100 个属性，iinf 限 1000 个图像项。ImageCollection 限 1000 条单目标引用，"
                "其他子 box 扫描仍按 1000 限制")
        note += "，不可按上下文配置"
        evidence = item + " crates/heif-core/tests/pair/collection.rs " + RELATIONSHIPS
        check = "局部验证"
    if (owner, name) == ("heif_security_limits", "max_number_of_tiles"):
        note = ("单层 Grid 主图或增益图的 dimg 图块位置限 1000 个，重复图块逐次计数。"
                "普通网格写入最多 999 个不透明图块或 499 对透明图块。ISO 网格写入另限制总项数为 1000，含图块、主图、增益图和 tmap。嵌套 Grid 和 iden 展开后最多访问 1000 项，含主图、中间层及关联辅助图。缺可独立配置的上游图块数限制")
        evidence, check = item + " " + GRID_INDEX + " " + GAIN_INDEX + " " + ISO_INDEX + " " + ISO_MUX + " " + TILE_WRITE, "局部验证"
    if owner == "heif_color_conversion_options" and name.startswith("preferred_chroma_"):
        note = {
            "preferred_chroma_upsampling_algorithm": "4:2:0 或 4:2:2 到 4:4:4 可选近邻或双线性。默认 RGB 解码仍用近邻",
            "preferred_chroma_downsampling_algorithm": "4:4:4 到 4:2:0 或 4:2:2 可选平均。向 4:2:0 下采样可用 sharpyuv-rs。"
                                                       "4:2:2 奇数宽末列单独验证 Rust 边界值",
        }[name]
        note = "PlanarImage::resample_chroma 显式转换 8/10/12 位平面，" + note + "，无全局算法偏好设置"
        evidence = "crates/heif-pixels/src/sampling.rs crates/heif-pixels/tests/sampling.rs"
        check = "局部验证"
    if (owner, name) == ("heif_color_conversion_options", "only_use_preferred_chroma_algorithm"):
        note = "显式 resample_chroma 遇到不支持的采样组合返回错误，P10.26 序列 SequenceColorOptions 可严格选择或回退平均，尚未覆盖全部静图路径"
        evidence, check = SEQUENCE_PROFILES, "局部验证"
    if (owner, name) == ("heif_decoding_options", "ignore_transformations"):
        note = "HEIC 和 AVIF 独立图及 Grid 主图与 Apple 或 ISO 21496-1 增益图分别应用自身的 irot、imir，GridDecoder::new(data, false) 按存储坐标读取单层主图网格，DerivedDecoder::new(data, false) 跳过所有层变换并检查原始尺寸能否拼接。OverlayDecoder::new(data, false) 跳过输入及画布变换。缺适用于全部解码入口的统一开关"
        evidence, check = DIRECTION + " " + TILE_READ + " " + OVERLAY + " " + NESTED_OVERLAY, "局部验证"
    if (owner, name) == ("heif_decoding_options", "convert_hdr_to_8bit"):
        note = "缺少 HDR 转 8 位的选项。decode_hdr、decode_iso_hdr 和可选的 decode_oppo_hdr 从 SDR 主图和增益图重建线性 HDR。8/10 位 PQ 和 10 位 BT.2020 HLG 反向映射也输出线性 RGB16。透明 HDR 另有 decode_hdr_rgba 和 decode_iso_hdr_rgba 输出线性 RGBA16"
    if (owner, name) == ("heif_decoding_options", "num_library_threads"):
        note = ("上游该字段当前忽略。Rust 的 decode_with_threads、decode_wide_with_threads、decode_hdr_with_threads、"
                "decode_iso_gain_map_rgb_with_threads、decode_iso_hdr_with_threads、decode_huawei_hdr_with_threads 和可选的 "
                "decode_oppo_hdr_with_threads 可指定图块并发预算，decode_iso_hdr_with_options 与两种格式的 decode_iso_hdr_rgba_with_options 通过 IsoHdrOptions.threads 设置预算，"
                "没有等价的选项字段")
    if owner == "heif_sequence_encoding_options":
        fields = {
            "version": "默认 3。SequenceProfile.copy_from 按共同版本覆盖且保留目标版本，空源不写。目标 0–4 与空源或源 0–4 共 30 组与原版一致",
            "output_nclx_profile": "默认沿用输入。支持平面同原色同传递函数的范围与 GBR、601、709、2020 非恒亮度矩阵转换。有限范围两端读取一致，和原版写入的像素不同。未覆盖任意 ICC 或传递函数转换",
            "color_conversion_options": "默认 v1、平均下采样、双线性上采样。支持最近邻和严格选择。平均 444→420 与原版一致，最近邻写入像素有差异。可选 SharpYUV 输出 420，禁用时非严格请求回退平均",
            "gop_structure": "支持全帧内、默认低延迟和不受限。x265 不受限最多 1 个 B 帧，libaom 零延迟。HEIC 的 with_b_frames 可指定连续 B 帧数，with_gop 支持开放 GOP 与分层 B 帧。原版 HEIC 重排变帧率出现时长错配，Rust 拒绝矛盾的顺序",
            "keyframe_distance_min": "v2 起传入 AOM kf_min_dist 和 x265 keyframeMin。0 保留后端默认。验证 2–4 及固定 3。未验证所有场景切换策略",
            "keyframe_distance_max": "v2 起 0 沿用原版插件配置，HEIC 10/12 位默认全帧内。1 强制独立帧，间隔上限 1,000,000。低延迟 2–4 同步点一致。HEIC 8 位不受限的同步位置有差异，写实际编码结果",
            "save_alpha_channel": "默认保留。v1 忽略关闭请求。v2/v3 关闭时 push_frame 不写 Alpha，不影响独立深度轨。预乘须保留 Alpha。两种格式 8/10/12 位核对轨数及每帧像素",
            "content_kind": "v3 自动由 pict 和 vide 解析为图像序列和视频，支持显式覆盖。同步传入辅助编码器。已验轨道与无损回读。未运行 libaom 3.14 起的有损 IQ 路径",
        }
        done = name in ("version", "save_alpha_channel")
        return Row("运行时字段", owner, name, text, "已实现" if done else "部分实现",
                   "已验证" if done else "局部验证", "P10.26 " + fields[name],
                   SEQUENCE_PROFILES + " " + SEQUENCE_ENCODE, "P10", origin)
    if (owner, name) == ("heif_security_limits", "max_memory_block_size"):
        note = "P10.26 SequenceMovie.samples_with_limit 在读取时限制单样本字节数。已验 4096 字节样本与 1024 字节限制。未覆盖其他内存分配"
        evidence, check = SEQUENCE_PROFILES, "局部验证"
    if owner == "heif_security_limits" and name in ("max_sequence_frames", "max_total_memory"):
        note = ("P10.26 SequenceLimits.max_sequence_frames 每轨检查 stsz 和 sdtp，默认 18,000,000。0 取消调用方限制。物理样本和每轮显示帧仍各限 1,000,000。循环受 max_plays 控制，缺原版逻辑帧总上限"
                if name == "max_sequence_frames" else
                "P10.26 SequenceLimits.max_index_bytes 在展开前累计检查各轨物理样本记录和块区间。samples_with_limit 限单个原始载荷。尚非整个上下文的分配总量上限")
        evidence, check = SEQUENCE_PROFILES, "局部验证"
    if (owner, name) == ("heif_decoding_options", "ignore_sequence_editlist"):
        note = "P10.26 两种格式 SequenceDecoder::with_libheif_options 可忽略编辑并只读一轮。HEIC 保留 ctts 重排。AVIF 也可用 SequenceOptions.ignore_edit_list 读物理顺序。with_playback 控制轮数。仍先校验编辑表，不跳过损坏结构"
        evidence, check = SEQUENCE_PROFILES + " " + AVIF_SEQUENCE + " docs/sequence-timeline.csv docs/sequence-timeline.zh-CN.md", "局部验证"
    if (owner, name) == ("heif_decoding_options", "num_codec_threads"):
        note = ("两种格式的 RGB8、宽通道 RGB(A)、RGBA8、连续和借用平面及复用输出均可指定线程数，"
                "含带 Alpha 的原生平面。每个解码器 1–64，默认 1。HEIC 的 SequenceDecoder::with_threads 指定颜色轨预算，辅助轨各 1 线程。HEIC 随机跳转对照 1、4 线程。AVIF 默认帧内并行，with_options 的 frame_delay 可启用颜色帧并行，最大 16 且不超过线程数。OverlayDecoder 按放置顺序逐层使用解码预算。交错输出还可用 decode_rgba_with_threads_and_precision 和 decode_wide_rgba_with_threads_and_precision 指定精度。按 ID 解码（含 Alpha 和 decode_depth）"
                "固定单线程。P10.26 序列 with_libheif_options 的 0 交给 dav1d 自动选择，HEIC 使用 1。HEIC Grid 主图和 AVIF 网格的 RGB8、宽通道 RGB(A) 与 Apple、ISO 21496-1 的 "
                "HDR 合成以线程数限制并发图块，"
                "每块单独请求一个解码线程。AVIF 独立 RGB10 增益图由 decode_iso_gain_map_rgb10_with_threads 把预算交给 dav1d，单张图片使用 max_frame_delay=1 保留帧内并行。启用 oppo 后，OPPO 主图也按此预算解码，内嵌 JPEG 使用一个解码器")
        evidence = ("crates/heif-avif/src/lib.rs crates/heif-heic/src/lib.rs crates/heif-avif/tests/decode.rs "
                    "crates/heif-heic/tests/decode.rs " + OVERLAY + " " + RGBA + " " + MULTI_REFERENCE + " " + GRID + " " + HDR + " " + OPPO_HDR + " " + VISUAL_SEQUENCE + " " + SEQUENCE_PROFILES)
        check = "局部验证"
    if (owner, name) == ("heif_encoding_options", "save_alpha_channel"):
        note = ("encode_rgba_with_options 和 encode_planar_with_alpha 为 RGBA8 或 8/10/12 位原生平面写入"
                "单张同编码、同尺寸、位深独立的单色 Alpha。ImageCollection::set_alpha 可另绑定已编码的单色图，"
                "detach 只解除关联，保留该图片。encode_iso_gain_map_with_alpha 单独保存无损 Alpha。丢弃 Alpha 须改用不透明编码入口，缺通用开关")
        evidence, check = GAIN_ALPHA + " " + ALPHA + " " + RELATIONSHIPS, "局部验证"
    if owner == "heif_color_conversion_options_ext" and name in (
            "alpha_composition_mode", "background_red", "background_green", "background_blue",
            "secondary_background_red", "secondary_background_green", "secondary_background_blue",
            "checkerboard_square_size"):
        note = ("Background::Solid 和 Background::Checkerboard 接受 RGB16 颜色，默认白色与 0xCCCC，边长 16，左上用第二色。"
                "边长 0 全用第一色。RgbaImage 和 WideImage 的 composite_at 支持图块坐标，默认 SourceOver，"
                "CompositeMode::Libheif 匹配 RGB 运算。AlphaImage::composite_libheif 限全范围 1/13/6 同位深，缺全局配置")
        evidence, check = BACKGROUND, "局部验证"
    if (owner, name) == ("heif_encoding_options", "image_orientation"):
        note = ("GridEncoder::finish 默认不附加方向。GridTransform::from_exif_orientation 支持 Exif 1–8，"
                "使用 finish_with_transforms 写入网格和子图块。独立图像可用 encode_with_orientation，或用 encode_with_transforms 按顺序指定裁剪和方向")
        evidence, check = DIRECTION + " " + TILE_WRITE, "局部验证"
    if owner == "heif_encoding_options" and name in ("output_nclx_profile",
                                                       "macOS_compatibility_workaround_no_nclx_profile"):
        note = ("8/10/12 位原生平面写全范围 1/13/6，RGB8 无损写 1/13/0，有损仅在码流标记色彩。"
                "同编码集合可混排这些配置。HEIC 和 AVIF 的 encode_hdr_with_threads 另写有限范围 9/16/9 或 9/18/9。"
                "IsoEncodeOptions.alternate 指定 tmap 备用 NCLX。未提供任意配置或开关")
        evidence = ("crates/heif-core/src/single.rs benchmarks/libheif/test_encode_formats.py docs/p6-native.zh-CN.md "
                    "tools/compatibility/alpha.rs tools/compatibility/alpha.c docs/p7-relationships.zh-CN.md " + WIDE + " " + HDR_FILE + " " + ISO_FILE)
        check = "局部验证"
    return Row("运行时字段", owner, name, text, "部分实现" if evidence else "未实现",
               check, note, evidence, phase_for(group, name), origin)


def build_options(data):
    ports = {
        "WITH_DAV1D": ("heif-avif 解码直接依赖 dav1d", "crates/heif-avif/build.rs"),
        "WITH_AOM_ENCODER": ("heif-avif 的 encode 特性", "crates/heif-avif/Cargo.toml"),
        "WITH_LIBDE265": ("heif-heic 解码直接依赖 libde265", "crates/heif-heic/build.rs"),
        "WITH_X265": ("heif-heic 的 encode 特性", "crates/heif-heic/Cargo.toml"),
    }
    for file in ["CMakeLists.txt", "libheif/CMakeLists.txt", "heifio/CMakeLists.txt"]:
        for i, line in enumerate(data[file].splitlines(), 1):
            m = re.match(r"\s*(option|plugin_option|set)\((.*)\)\s*$", line, re.I)
            if not m or "optionVariableName" in line:
                continue
            command = m[1].lower()
            if command == "set" and " CACHE " not in line:
                continue
            args = shlex.split(m[2])
            if command == "set":
                entries = [(args[0], args[1], args[-1])]
            elif command == "option":
                entries = [(args[0], args[2] if len(args) > 2 else "OFF",
                            args[1] if len(args) > 2 else "")]
            else:
                entries = [("WITH_" + args[0], args[2], args[1]),
                           ("WITH_" + args[0] + "_PLUGIN", args[3], args[1] + " as plugin")]
            for name, default, description in entries:
                note, evidence = ports.get(name, ("未映射到 Rust 构建或发布配置", ""))
                partial = bool(evidence)
                phase = "P12"
                detail = f"默认 {default or '空'} {description}".strip()
                if name == "BUILD_FRAMEWORK":
                    detail += " (APPLE)"
                if name == "WITH_GEOTIFF":
                    detail += " (TIFF_FOUND)"
                if name.startswith("WITH_") and not name.endswith("_PLUGIN") and name not in ports:
                    phase = "P11"
                if name.startswith(("WITH_EXAMPLE", "WITH_FUZZ", "WITH_GDK", "FUZZING_", "BUILD_")):
                    phase = "P13"
                if name in ("WITH_GEOTIFF", "WITH_LIBPNG_INTERNAL", "ENABLE_COVERAGE"):
                    phase = "P13"
                if name == "WITH_REDUCED_VISIBILITY":
                    phase = "P12"
                if name == "WITH_HEADER_COMPRESSION":
                    phase = "P9"
                if name.startswith("WITH_LIBSHARPYUV"):
                    phase = "P6"
                if name == "ENABLE_PARALLEL_TILE_DECODING":
                    phase = "P8"
                    note = "Rust 的 HEIC 与 AVIF Grid 主图与分块增益图可在运行时按图块并行，缺控制此能力的构建开关"
                yield Row("构建配置", file, name, detail, "部分实现" if partial else "未实现",
                          "仅源码核对" if partial else "未验证", note, evidence, phase, loc(file, i))
    file = "CMakePresets.json"
    for preset in json.loads(data[file])["configurePresets"]:
        name = preset["name"]
        source = anchor(data, file, f'"name": "{name}"')
        settings = ", ".join(f"{k}={v}" for k, v in preset["cacheVariables"].items())
        yield Row("构建预设", file, name, settings, "未实现", "未验证",
                  "缺少等价构建组合", "", "P12", source)
    for key, file in [("LIBHEIF_PLUGIN_PATH", "plugins_unix.cc"),
                      ("LIBHEIF_PLUGIN_PATH", "plugins_windows.cc"),
                      ("LIBHEIF_SECURITY_LIMITS", "context.cc")]:
        yield Row("环境变量", file, key, "getenv", "未实现", "未验证",
                  "Rust 核心未读取此变量", "", "P12", anchor(data, "libheif/" + file, key))


def strip_comments(body):
    # Keep line and column locations stable for upstream links.
    return re.sub(r'/\*.*?\*/|//[^\n]*', lambda m: re.sub(r'[^\n]', ' ', m[0]), body, flags=re.S)


def cpp_guards(body):
    stack = []
    for i, line in enumerate(body.splitlines(), 1):
        m = re.match(r"\s*#\s*(if|ifdef|ifndef|else|elif|endif)\b(.*)", line)
        if m:
            if m[1] == "endif":
                stack.pop()
            elif m[1] == "else":
                stack[-1] = f"!({stack[-1]})"
            elif m[1] == "elif":
                stack[-1] = m[2].strip()
            else:
                stack.append(({"if": "", "ifdef": "defined", "ifndef": "!defined"}[m[1]] + " " + m[2].strip()).strip())
        yield i, tuple(stack)


def encoder_parameters(data):
    """Use actual registrations, excluding comments. Retain conditional branches."""
    for file, raw in sorted(data.items()):
        if not re.fullmatch(r"libheif/plugins/encoder_\w+\.cc", file):
            continue
        backend = file.split("encoder_")[-1][:-3]
        phase = {"aom": "P6", "x265": "P6", "mask": "P10"}.get(backend, "P11")
        body = strip_comments(raw)
        guards = dict(cpp_guards(body))
        names = dict(re.findall(r'(kParam_\w+)\s*=\s*"([^"]+)"', raw))
        names.update(heif_encoder_parameter_name_quality="quality",
                     heif_encoder_parameter_name_lossless="lossless")
        arrays = {}
        for key, values in re.findall(r'(\w+)\s*\[\s*\d*\]\s*=\s*\{([^{}]+)\}', body):
            arrays[key] = " | ".join(filter(None, [arrays.get(key), values]))
        for m in re.finditer(r'p->name\s*=\s*(\w+|"[^"]+");', body):
            line = body.count("\n", 0, m.start()) + 1
            key = m[1]
            name = key.strip('"') if key.startswith('"') else names[key]
            block = re.split(r'd\[i\+\+\]|p->name\s*=|return ', body[m.end():], maxsplit=1)[0]
            fields = []
            for k, v in re.findall(r'p->(?:\w+\.)?(\w+)\s*=\s*([^;]+);', block):
                v = compact(v).removeprefix("heif_encoder_parameter_type_")
                if k in ("version", "num_valid_values") or v == "NULL":
                    continue
                if k == "valid_values":
                    v = compact(arrays.get(v, v))
                if (backend, name, k) == ("aom", "speed", "maximum"):
                    v += " (libaom >= 3)" if v == "9" else " (libaom < 3)"
                if (backend, name, k) == ("aom", "threads", "default_value"):
                    v = "hardware_concurrency，未知时 4，上限 64"
                fields.append(k + "=" + v)
            if guards[line]:
                fields.append("条件 " + " && ".join(guards[line]))
            note, evidence, check = "未提供同名参数", "", "未验证"
            impl = "未实现"
            parameter_phase = phase
            if backend == "aom" and name in ("quality", "threads", "speed"):
                if name == "speed":
                    note = "当前固定为 6"
                    evidence, check = "crates/heif-avif/src/aom.c", "仅源码核对"
                else:
                    note = ("支持 0–100 有损输入，AlphaOptions 可单独指定 Alpha 质量" if name == "quality" else
                            "RGB8、RGBA8 和原生平面有损、无损编码均可选 1–64 线程，默认 1。"
                            "Alpha 沿用主图线程预算，encode_with_thumbnail 固定单线程")
                    evidence, check = "crates/heif-avif/tests/encode.rs " + ALPHA, "局部验证"
                impl = "部分实现"
            if backend == "aom" and name in ("lossless-alpha", "alpha-quality", "alpha-min-q", "alpha-max-q"):
                parameter_phase = "P7"
                if name in ("lossless-alpha", "alpha-quality"):
                    mode = ("EncodeMode::Lossless" if name == "lossless-alpha" else
                            "EncodeMode::Lossy（0–100）")
                    note = (f"RGBA8 和原生平面可用 AlphaOptions.alpha 独立指定 {mode}，"
                            "缺同名参数接口及反射")
                    evidence = ALPHA + " crates/heif-avif/src/aom.c"
                    impl, check = "部分实现", "局部验证"
                else:
                    note = "AlphaOptions 只指定质量或无损模式，未开放 Alpha 量化器上下限"
            if backend == "x265":
                fixed = {"preset": "medium", "tune": "ssim", "tu-intra-depth": "2"}
                if name in fixed:
                    note = "固定为 " + fixed[name] + "，未提供选择器"
                    evidence, impl, check = "crates/heif-heic/src/x265.c", "部分实现", "仅源码核对"
                if name == "quality":
                    note = ("支持 0–100，CRF = (100 − quality) / 2。低质量 4:4:4 在 Q0、Q10 等档位有跨解码器色度差异，"
                            "部分 12 位样本还涉及亮度。HEIC 独立 Alpha 质量是 Rust 扩展，未提供参数反射")
                    evidence = ("crates/heif-heic/tests/encode.rs benchmarks/libheif/test_benchmark.py "
                                "benchmarks/libheif/check_heic444.py docs/heic-encode.zh-CN.md docs/p6-native.zh-CN.md " + ALPHA)
                    impl, check = "部分实现", "局部验证"
            if backend in ("aom", "x265") and name in ("chroma", "lossless"):
                note = {
                    "chroma": "8/10/12 位原生输入保留单色、4:2:0、4:2:2 或 4:4:4。RGB8 有损转 4:2:0，"
                              "无损转 4:4:4 GBR。RGBA8 和原生平面可另写单色 Alpha，encode_planar_with_alpha_depth 可独立指定位深，缺独立采样选项",
                    "lossless": "支持 RGB8、RGBA8 和 8/10/12 位单色、4:2:0、4:2:2、4:4:4 平面无损。"
                                "可单独设置 Alpha 无损，尚无通用参数反射",
                }[name]
                evidence = ("benchmarks/libheif/test_encode_formats.py docs/p6-encode.zh-CN.md docs/p6-native.zh-CN.md "
                            + WIDE + " " + ALPHA)
                impl, check = "部分实现", "局部验证"
            if backend in ("x265", "aom") and name in ("quality", "lossless"):
                note += "。IsoEncodeOptions.base 与 gain 分别选择主图和增益图的有损质量或无损模式"
                evidence += " " + ISO_FILE
            if backend == "aom" and name == "tune":
                note = ("主图无损固定 SSIM，有损按 libaom 版本选择 SSIM 或 IQ。"
                        "Alpha 在主辅均无损时使用 SSIM，其余使用 PSNR，未开放选项")
                evidence, impl, check = "crates/heif-avif/src/aom.c", "部分实现", "仅源码核对"
            if "0" in guards[line]:
                impl, check, note = "未实现", "上游停用", "上游 #if 0"
            yield Row("编码器参数", backend, name, " / ".join(fields), impl, check,
                      note, evidence, parameter_phase, loc(file, line))
        for m in re.finditer(r'strncmp\(name, "(\w+:)"', body):
            yield Row("透传参数", backend, m[1] + "*", "后端自定义参数前缀", "未实现",
                      "未验证", "未提供原生参数透传", "", phase, loc(file, body.count("\n", 0, m.start()) + 1))


def p11_backend(fmt, direction, backend):
    # Roadmap labels only. External players do not implement a codec in Rust.
    if fmt in ("AVIF", "HEIC"):
        if direction == "解码":
            return "P11.1 验证替代解码器、排空及描述切换"
        return "P11.7 验证替代编码器、序列头与关键帧"
    return {
        "JPEG": "P11.2 验证图像项、mjpg 样本与单包输出上限",
        "uncompressed": "P11.9 验证 unci、uncv、分量布局和分块",
        "JPEG2000": "P11.4 验证 JPEG 2000 图像项和分量",
        "HTJ2K": "P11.4 单独验证高吞吐量码流能力",
        "AVC": "P11.5 验证 AVC 配置和帧重排",
        "VVC": "P11.6 验证 VVC 配置与延迟输出",
    }[fmt]


def codecs(data):
    encoding = ("8/10/12 位单色、4:2:0、4:2:2、4:4:4 原生平面及 RGB8 有损与无损编码，可选 1–64 线程。"
                "RGBA8 和原生平面可写单张同编码、同尺寸、位深独立的单色 Alpha。AlphaOptions 分别设置主辅图质量或无损模式。"
                "独立图可用 encode_with_orientation 或 encode_with_transforms 写入方向或裁剪。mux_derived_with_auxiliaries 可挂接独立辅助层。mux_derived_with_graphs 支持多层 Alpha 和 ISO 增益图。mux_overlay_graph 可写入至多 3 层叠加图和 Grid 或 iden 输入。"
                "普通 RGB8 和 RGBA8 网格可用 encode_grid、encode_grid_rgba 或 GridEncoder::add_tile 写入。原生平面用 encode_grid_planar 或 encode_grid_planar_with_alpha 整图写入，GridEncoder::add_planar_tile 和 add_planar_tile_with_alpha 可乱序写入原生图块")
    decoding = ("8/10/12 位单色、4:2:0、4:2:2 和 4:4:4，支持 RGB8、宽通道 RGB(A)、连续和借用平面及复用输出。"
                "单张同编码、同尺寸、位深独立的单色 Alpha 支持原生平面读取、借用、复用和 decode_wide_rgba 大小端输出。默认 AlphaPrecision::Preserve 保留宽字透明度层次，AlphaPrecision::Libheif 复现原版量化。"
                "多辅助图中可按 ID 解码带 Alpha 的图片或用 decode_depth 单独读取深度图。RGBA8 支持 8 位底图。"
                "GridDecoder 支持原生平面、随机访问、主图及子图块的有序裁剪与方向变换。DerivedDecoder 支持多层不透明 Grid 和 iden。整图入口另支持根项独立 Alpha 和 ISO 增益图。OverlayDecoder 支持至多 3 层叠加图，compose_linear 执行跨色域合成。独立增益图按顺序裁剪。decode_wide_like_libheif 复现高位深跨块插值。AlphaImage::composite_libheif 另支持有限的原版背景合成路径")
    derived = DIRECTION + " " + DERIVED_AUX + " " + NESTED_OVERLAY
    derived += " " + OVERLAY_DERIVED + " " + OVERLAY_GAMUT + " " + AUX_GRAPHS
    reports = derived + " " + TILE_WRITE + " " + GAIN_ALPHA + " docs/p6-encode.zh-CN.md docs/p6-native.zh-CN.md " + WIDE + " " + ALPHA + " " + ALPHA_BENCH
    decode_reports = (GAIN_CROP + " " + derived + " " + TILE_READ + " " + BACKGROUND + " " + GAIN_ALPHA + " docs/p6-depth.zh-CN.md docs/p6-planes.zh-CN.md docs/p6-buffers.zh-CN.md docs/p6-12bit.zh-CN.md "
                      + WIDE + " " + RGBA + " " + MULTI_REFERENCE + " " + OWNED_ALPHA + " " + ALPHA_BENCH)
    paths = {
        ("HEIC", "编码", "x265"): (encoding + "。独立 Alpha 质量是 Rust 扩展，默认 Alpha 线程由 x265 调度。"
                                  "不透明原生平面可原地补边。build ≥ 199 按可见尺寸选择 CTU。支持 BT.2020 PQ、HLG 10 位 4:2:0 单图编码。"
                                  "encode_iso_gain_map 支持 ISO 21496-1 的 SDR 正向和 HDR 反向底图，增益图为 Y8 或 RGB8。encode_iso_gain_map_with_alpha 另支持独立位深的无损 Alpha 和预乘",
                                  reports + " docs/p6-buffers.zh-CN.md crates/heif-heic/tests/encode.rs " + HDR_FILE + " " + HDR_SIGNAL + " " + ISO_INTEROP),
        ("HEIC", "解码", "libde265"): (decoding + "。带 Alpha 的 10/12 位 HEIC 可直接输出 RGBA8。独立图支持有序裁剪、旋转和镜像。另支持 HEIC Grid 主图 RGB8、宽通道 RGB(A)、"
                                      "图块并发和主图方向变换。可解码独立或分块的 Apple 增益图和 ISO 21496-1 "
                                      "Y8、RGB8 增益图。decode_hdr 与 decode_iso_hdr 合成为 Rust 扩展。decode_hdr_rgba 与 decode_iso_hdr_rgba_with_options 可将直通或预乘输入合成为线性 RGBA16。decode_iso_hdr_with_options 可指定亮度余量和 D65 输出原色。三组参数另支持同比非整数缩放，8/10 位 PQ 和 10 位 BT.2020 HLG 可反向映射，支持在备用原色应用增益。ISO 合成支持矩阵 ICC 的逐通道曲线，Grid 主图可单独使用 A2B0。"
                                      "启用 oppo 后，OPPO 主图仍用 HEVC，私有 JPEG 增益图另用 libturbojpeg。"
                                      "部分低质量 4:4:4 样本与 FFmpeg 的色度或亮度结果不同",
                                      decode_reports + " docs/heic-public.zh-CN.md docs/heic-public.csv crates/heif-heic/tests/alpha.rs docs/p6-native.zh-CN.md "
                                      "benchmarks/libheif/check_heic444.py crates/native/hdr/applied.rs docs/heic-iso-advanced.zh-CN.md docs/heic-iso10.zh-CN.md " + GRID + " " + HDR + " " + OPPO_HDR + " " + ICC_INPUT),
        ("AVIF", "解码", "dav1d"): (decoding + "。12 位要求 AV1 Professional Profile。支持单时间层的非默认 a1op，decode_item_planar_at_operating_point 可显式选取独立项的操作点。无 pitm 的 avis 可按 ID 读唯一独立静态项。独立 AVIF 支持裁剪、旋转和镜像。AVIF Grid 支持 RGB8、宽通道、独立 Alpha 和并行图块。"
                                 "ISO 21496-1 支持 av01 或单层 Grid、Y8 与 RGB8、10 位 sRGB 底图和等大独立 RGB10 增益图、PQ 和 HLG 反向合成，decode_iso_hdr_with_options 输出线性 RGB16，decode_iso_hdr_rgba_with_options 支持直通与预乘输入，保留独立位深的 Alpha。decode_iso_hdr_rgba_libavif 支持特定 PQ 4:4:4 底图与 I420 增益图的整型线性合成",
                                 decode_reports + " docs/avif-selection.csv benchmarks/avif-gain/selection.py crates/heif-avif/tests/av1_items.rs docs/avif-alpha-precision.csv benchmarks/avif-gain/official.py crates/heif-avif/src/alpha_grid.rs crates/heif-avif/tests/alpha_gain.rs crates/native/hdr/alpha.rs benchmarks/avif-gain/alpha-hdr.py docs/alpha-hdr.csv docs/avif-alpha.csv benchmarks/avif-gain/alpha-libavif.py crates/native/hdr/libavif.rs crates/heif-avif/src/gain_scale.rs benchmarks/avif-gain/transparent.py benchmarks/avif-gain/stages.py docs/avif-hdr.zh-CN.md docs/avif-hdr.csv docs/avif-hdr-stages.csv docs/avif-hdr-compat.csv crates/native/transform.rs crates/heif-avif/tests/transform.rs docs/avif-official.csv crates/heif-avif/tests/alpha.rs crates/native/hdr/rgb10.rs benchmarks/avif-gain/public.py " + AVIF_GAIN),
        ("AVIF", "编码", "libaom"): (encoding + "。encode_iso_gain_map 支持 ISO 21496-1 的单图或分块 SDR 底图及 10 位 PQ、HLG 反向单图。"
                                 "主图与增益图可独立设置质量或无损模式。encode_iso_gain_map_with_alpha 支持无损 Alpha 和预乘。面向 libavif 解码时应选同位深。普通 AVIF 奇数画布的有损网格改用 4:4:4",
                                 reports + " crates/heif-avif/tests/encode.rs crates/heif-avif/src/aom.c " + AVIF_GAIN),
    }
    for i, line in enumerate(data["README.md"].splitlines(), 1):
        if not line.startswith("|") or line.startswith(("| Format", "|:")):
            continue
        fmt, decoders, encoders = (s.strip() for s in line.strip("|").split("|"))
        for direction, backends in [("解码", decoders), ("编码", encoders)]:
            for backend in backends.split(", "):
                impl, check = "未实现", "未验证"
                note, evidence, phase = "未接入此后端", "", "P11"
                key = (fmt, direction, backend)
                if key in paths:
                    note, evidence = paths[key]
                    if direction == "编码":
                        note += "。SequenceEncoder 支持全帧内与低延迟编码、独立 Alpha 与深度、透明或派生图封面、同编码多静图集合和末帧排空"
                        if backend == "x265":
                            note += "。with_gop 选择 CRA 或 IDR、平坦或分层 B 帧、ctts v0 或 v1。原版 libde265 插件会漏交部分分层画面"
                    else:
                        note += "。SequenceDecoder 已验证与原版双向互读、变帧时长、独立 Alpha 及循环。另核对多静图共存、深度标定和原生平面"
                    evidence += " " + SEQUENCE_ENCODE
                    impl, check, phase = "部分实现", "局部验证", "P6"
                if phase == "P11":
                    note = "未接入。" + p11_backend(fmt, direction, backend)
                    evidence = "docs/p11-plan.zh-CN.md"
                    if direction == "解码" and fmt in ("HEIC", "AVIF") and backend in ("libaom", "ffmpeg"):
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.1 支持显式选取、不透明主图、派生图及动画轨。已验证短流、延迟排空、循环和多描述。独立透明静图与硬件解码未覆盖"
                        if fmt == "AVIF":
                            note += "。多层和非默认操作点仍需 dav1d"
                        evidence += (" crates/heif-core/src/backend.rs crates/native/backend.rs crates/native/decoder.c"
                                     " crates/native/decoder.rs docs/decoder-backends.zh-CN.md docs/decoder-interop.csv"
                                     " docs/decoder-public.csv docs/decoder-differences.csv docs/decoder-tracks.csv")
                    if direction == "编码" and backend in ("rav1e", "svt-av1", "kvazaar"):
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.7 支持静图、变时长序列和独立 Alpha 选择。"
                        note += {
                            "rav1e": "支持 8/10/12 位、分块和最小量化值。严格入口拒绝无损请求。P11.12 420 转 422 可选默认回退或仅用首选算法",
                            "svt-av1": "8/10 位 4:2:0，静图可填充，Alpha 另选编码器。2.3.0 无损不可用，4.3.0 核对无损与新增调优项",
                            "kvazaar": "8 位单色及 4:2:0，支持无损。单进程单实例，多轨需搭配 x265",
                        }[backend]
                        source = {"svt-av1": "svt", "rav1e": "rav1e", "kvazaar": "kvazaar"}[backend]
                        evidence += (f" crates/heif-{fmt.lower()}/src/{source}.c crates/native/encoder_choice.rs"
                                     " crates/native/sequence_encode.rs docs/alt-encoders.zh-CN.md docs/alt-interop.csv"
                                     " docs/alt-parameters.csv docs/alt-encoding.csv docs/alt-lossless.csv")
                    if fmt == "VVC":
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.6 支持 vvc1 静图、动画及混合轨，校验参数集、长度与图像尺寸。"
                        if backend == "vvdec":
                            note += "默认优先选择已编译的 vvdec，核对 32 线程延迟、排空与结束状态。ARM64 的 3.3.0 使用标量，九组均与 FFmpeg 一致，六组与默认分派有差异"
                            evidence += " crates/heif-vvc/bridge.cc docs/p13-vvc-arm64.csv"
                        elif backend == "ffmpeg":
                            note += "需有 VVC 解码器的 FFmpeg，核对原生平面、循环、跳转及描述切换"
                        elif backend == "uvg266":
                            note += "8 位输入，修正 SPS 标称帧率。单进程仅允许一个活动编码器，未提供可靠的无损模式"
                        else:
                            note += "支持 8/10 位灰度、4:2:0 和重排帧。原版插件仅接收 8 位输入。变速 B 帧需校验剪辑起点"
                        evidence += (" crates/heif-vvc/src/lib.rs crates/heif-vvc/src/encode.rs"
                                     " crates/heif-core/src/vvc.rs docs/vvc.zh-CN.md docs/vvc-interop.csv"
                                     " docs/vvc-encoding.csv docs/vvc-latency.csv docs/vvc-switch.csv docs/vvc-reorder.csv docs/vvc-lossless.csv")
                    if fmt == "AVC":
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.5 支持 avc1 静图和动画，验证循环、随机跳转和描述切换。"
                        if backend == "x264":
                            note += "8/10 位原生平面，QP 0 无损，按展示时长写入 B 帧时间。P11.12 支持可信 x264:* 的顺序覆盖和独立序列头，校验输入平面布局，仅限逐行"
                        elif backend == "openh264":
                            note += "限 8 位，重排轨需要 FFmpeg 复核，重建不一致时拒绝交付"
                        else:
                            note += "8/10 位灰度及三种 YUV 采样。拒绝时间表与解码顺序矛盾的轨道"
                        evidence += (" crates/heif-avc/src/lib.rs crates/heif-avc/src/encode.rs"
                                     " crates/heif-core/src/avc.rs docs/avc.zh-CN.md docs/avc-interop.csv"
                                     " docs/avc-encoding.csv docs/avc-reorder.csv docs/avc-switch.csv")
                    if fmt in ("JPEG2000", "HTJ2K"):
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.4 支持 j2k1 静图和 j2ki 轨的无符号 8/10/12 位灰度及三种 YUV 采样。"
                        if direction == "编码":
                            note += ("OpenJPEG 支持无损和质量 0–100，P11.12 支持两种色度转换策略" if fmt == "JPEG2000" else
                                     "逐样本新建 OpenJPH 编码器。多帧仅验证 Rust 写出，原版写第二帧触发断言")
                        elif fmt == "HTJ2K" and backend == "ffmpeg":
                            note += "需 FFmpeg 7 以上。可逆码流复核像素，56 组重建有误被拒绝。原版多帧仅能拆帧比对"
                        else:
                            note += "同后端原生像素一致。未覆盖索引色渲染和有符号像素交付"
                        evidence += (" crates/heif-j2k/src/lib.rs crates/heif-j2k/bridge.cc"
                                     " crates/heif-core/src/jpeg2000.rs docs/jpeg2000.zh-CN.md"
                                     " docs/j2k-interop.csv docs/j2k-encoding.csv docs/j2k-levels.csv")
                    if fmt == "uncompressed":
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.3 内建 unci 和 uncv 分量读写，支持五种交错。P11.9 "
                        note += ("静图支持整图、图块、行及像素压缩和内存分块写入。缺增量写文件" if direction == "编码"
                                 else "验证 Grid、单块、混合精度和 Bayer。缺多 Y 交错与复杂派生图")
                        evidence += (" crates/heif-core/src/uncompressed.rs crates/heif-core/src/uncompressed/file.rs"
                                     " docs/uncompressed.zh-CN.md docs/uncompressed-interop.csv docs/uncompressed-suites.csv")
                    if fmt == "JPEG":
                        impl, check = "部分实现", "局部验证"
                        note = "已接入。P11.2 8 位 jpeg 主图与 mjpg 轨，支持灰度、彩色和分离 jpgC。"
                        if direction == "编码":
                            note += "libjpeg-turbo 全帧内编码，质量 0–100。未覆盖独立透明图或高位深"
                        elif backend == "ffmpeg":
                            note += "可选 MJPEG 软件解码，保留色度采样。硬件解码未覆盖"
                        else:
                            note += "libjpeg-turbo 输出单色或 4:2:0，按样本核对 SOF。未覆盖 CMYK 和高位深"
                        evidence += (" crates/heif-jpeg/src/lib.rs crates/heif-jpeg/src/bridge.c"
                                     " docs/jpeg.zh-CN.md docs/jpeg-interop.csv docs/jpeg-encoding.csv docs/jpeg-budget.csv docs/jpeg-hidden.csv")
                if phase == "P11" and fmt in ("JPEG2000", "HTJ2K"):
                    note += "。P11.10 核对 RGB8 转 4:4:4 的有损与可逆编码" if direction == "编码" else "。P11.10 对照主头与图块限制"
                    if fmt == "JPEG2000":
                        note += "，原生静图另支持无符号 16 位"
                    evidence += " crates/heif-j2k/src/native.rs docs/codec-tests.zh-CN.md docs/codec-cross-read.csv"
                if phase == "P11" and direction == "解码" and fmt in ("HEIC", "AVIF", "AVC", "JPEG"):
                    note += "。P11.10 按静图声明限制流内编码尺寸"
                    evidence += " crates/heif-core/src/backend.rs docs/codec-tests.zh-CN.md docs/codec-upstream.csv"
                if phase == "P11":
                    evidence += " docs/backend-switches.csv docs/backend-builds.csv"
                    if direction == "编码":
                        evidence += " docs/backend-parameters.zh-CN.md docs/backend-values.csv"
                yield Row(direction, fmt, backend, f"{fmt} {direction}", impl, check,
                          note, evidence, phase, loc("README.md", i))


def runtime_defaults(data):
    """Extract upstream initializers, keeping nested and standalone defaults distinct."""
    defaults = {}
    for owner, source, start in [
        ("heif_security_limits", "libheif/security_limits.cc", "global_security_limits{"),
        ("heif_decoding_options", "heif_decoding", "options.version = 10;"),
        ("heif_encoding_options", "heif_encoding", "options.version = 8;"),
        ("heif_sequence_encoding_options", "heif_sequences", "options->version = 3;"),
        ("heif_color_conversion_options_ext", "heif_color", "options.version = 1;"),
        ("heif_unci_image_parameters", "heif_uncompressed", "params->version = 1;"),
    ]:
        if "/" not in source:
            source = "libheif/api/libheif/" + source + ".cc"
        text = data[source]
        block = text[text.index(start):].split("\n}", 1)[0]
        if owner == "heif_security_limits":
            for name, value in re.findall(r"^\s*\.(\w+) = ([^,\n]+)", block, re.M):
                defaults[owner, name] = value
        else:
            for line in block.splitlines():
                assign = re.match(r"\s*((?:(?:options|params)(?:->|\.)\w+ = )+)([^;]+);", line)
                if assign:
                    for name in re.findall(r"(?:->|\.)(\w+)", assign[1]):
                        defaults[owner, name] = assign[2]
    # These fields have different values in the standalone and embedded initializers.
    owner = "heif_color_conversion_options"
    defaults[owner, "version"] = "1"
    defaults[owner, "preferred_chroma_downsampling_algorithm"] = "嵌套 average，独立初始化有 SharpYUV 时选 sharp_yuv"
    defaults[owner, "preferred_chroma_upsampling_algorithm"] = "bilinear"
    defaults[owner, "only_use_preferred_chroma_algorithm"] = "嵌套 false，独立初始化 true"
    return defaults


def extra_codecs(data):
    for fmt, direction, backend, path, symbol, phase in [
        ("HEIC", "解码", "WebCodecs", "plugins/decoder_webcodecs", "heif_compression_HEVC", "P11"),
        ("mask", "解码", "built-in", "image-items/mask_image", "ImageItem_mask::decode_compressed_image", "P10"),
        ("mask", "编码", "built-in", "plugins/encoder_mask", "heif_compression_mask", "P10"),
    ]:
        note, evidence = "缺少对应后端", ""
        status, verified = "未实现", "未验证"
        if backend == "WebCodecs":
            status, verified = "部分实现", "局部验证"
            note = "已接入。P11.8 浏览器异步解码单层 hvc1 主图和序列。取决于系统能力，未覆盖派生图、辅助图与全部变换。"
            evidence = ("docs/p11-plan.zh-CN.md docs/webcodecs.zh-CN.md docs/webcodecs.csv "
                        "docs/web-public.csv docs/web-playback.csv crates/heif-webcodecs/webcodecs.mjs")
        yield Row(direction, fmt, backend, "源码补充路径", status, verified,
                  note, evidence, phase, anchor(data, "libheif/" + path + ".cc", symbol))


def cli_option(kind, tool, name, detail, origin):
    # package_cli.py checks the entire spelling + source location inventory.
    # Only short, self-contained actions are fully covered by parser probes.
    evidence = ("CMakeLists.txt benchmarks/c-api/package_cli.py docs/p13-options.csv "
                "docs/p13-development.csv docs/p13-commands.csv")
    state = "部分实现", "局部验证"
    if name in {"-h", "--help", "-v", "--version"}:
        note = "上游工具链接 Rust ABI。双架构核对退出码、标准输出和错误输出，版本检查使用隔离插件目录。"
        state = "已实现", "已验证"
    elif "HEIF_ENABLE_EXPERIMENTAL_FEATURES" in detail:
        note = "release 和原版稳定构建均拒绝。develop 经稳定 ABI 启用并交叉读回"
        if name == "--component-content-ids":
            note += "三个非压缩分量的 GIMI 标识。"
        elif name in {"--vmt-metadata", "--binary-metadata-track", "--metadata-track-uri"}:
            note += "动画轨关联的 WebVMT  JSON 和二进制元数据样本。"
        else:
            note += "命名 MIME 与内嵌 Turtle 附件。"
        evidence += " cmake/MetadataCLI.cmake benchmarks/c-api/package.c docs/p13-metadata.csv"
    elif name in {"--list-encoders", "--list-decoders"}:
        note = "隔离外部模块后核对内置后端 ID、名称、版本和列表顺序。第三方模块组合待验。"
    elif name in {"--add-pyramid-group", "--tiling-method"}:
        note = "选项解析与上游一致。未接入实验性 tili 和金字塔组写入。"
    elif tool == "heif-test" and name == "--decode-img":
        note = "双平台按主图 ID 直读 351 份公开样本，350 份原生平面一致，1 份仅 Rust 输出像素。其他 ID 待验。"
        evidence += " benchmarks/c-api/package_public.py docs/p13-cli-public.csv"
    elif (tool, name) in {
            ("heif-enc", "-q"), ("heif-enc", "-o"), ("heif-dec", "--strict"),
            ("heif-dec", "--decoder"),
            ("heif-thumbnailer", "-s"), ("heif-thumbnailer", "-p")}:
        note = "核对选项解析并在 96×64 HEIC、AVIF 的编码、解码或缩略图流程实测。其他参数值及组合待验。"
    elif tool == "heif-enc" and name in {"-U", "-S", "--fps"}:
        note = "核对选项解析。开发构建实测非压缩分量标识或 25 fps 动画元数据轨，其他配置待验。"
        evidence += " benchmarks/c-api/package.c docs/p13-metadata.csv"
    elif tool == "heif-gen-bayer" and name in {"--bit-depth", "-p"}:
        note = "核对选项解析和 8、12 位 RGGB 平面双向互读，其他布局待验。"
        evidence += " benchmarks/c-api/package.c"
    else:
        note = "上游工具链接 Rust ABI。两种预设核对选项识别与输出，实际操作及参数组合待验。"
    return Row(kind, tool, name, detail, *state, note, evidence, "P13", origin)


def cli_options(data):
    for file, raw in sorted(data.items()):
        if not file.startswith("examples/") or not file.endswith(".cc"):
            continue
        body = strip_comments(raw)
        tool = file.split("/")[-1][:-3].replace("_", "-")
        guards = dict(cpp_guards(body))
        for i, line in enumerate(body.splitlines(), 1):
            long = re.search(r'"([\w-]+)"\s*,\s*((?:no|required|optional)_argument)\s*,(.*)\}', line)
            if long:
                detail = long[2] + " / " + compact(long[3])
                if guards[i]:
                    detail += " / " + " && ".join(guards[i])
                yield cli_option("长选项", tool, "--" + long[1], detail, loc(file, i))
        short = re.search(r'getopt(?:_long)?\(argc, argv,\s*("[^,)]*)', body)
        if short:
            for m in re.finditer(r'"(\w[\w:]*)"', short[1]):
                line = body.count("\n", 0, short.start(1) + m.start()) + 1
                for key, arg in re.findall(r'(\w)(:*)', m[1]):
                    detail = "需要参数" if arg else "无参数"
                    if guards[line]:
                        detail += " / " + " && ".join(guards[line])
                    yield cli_option("短选项", tool, "-" + key, detail, loc(file, line))
