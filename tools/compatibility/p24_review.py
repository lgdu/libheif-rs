# SPDX-License-Identifier: LGPL-3.0-or-later
"""Project P24 runtime checks onto the corresponding non-feature inventories."""
from collections import defaultdict
import csv
from dataclasses import replace
import shlex

from catalog import ROOT


def desktop_calls(api):
    """Keep the experimental entry points out of the stable call census."""
    required = {row.name for row in api if row.kind == "C 函数"}
    result = {}
    for target in ("linux-x86_64", "linux-aarch64", "macos-arm64", "windows-gnu", "windows-msvc"):
        path = ROOT / f"docs/p24/p24-direct-{target}.csv"
        with path.open(newline="") as f:
            rows = list(csv.DictReader(f))
        if len(rows) != len(required) or {r["symbol"] for r in rows} != required:
            raise ValueError(f"Missing or repeated {target} client functions")
        for row in rows:
            if (row["target"] != target or not row["clients"] or int(row["rust_calls"]) < 1
                    or row["upstream_calls"] != row["rust_calls"]):
                raise ValueError(f"Unpaired calls for {target} {row['symbol']}")
            group = result.setdefault(row["symbol"], {"clients": row["clients"], "counts": {}})
            if row["clients"] != group["clients"]:
                raise ValueError(f"Different {target} clients for {row['symbol']}")
            group["counts"][target] = int(row["rust_calls"])
    return result


def latest(row, note, files, *, verified=False):
    evidence = " ".join(dict.fromkeys(files.split() + row.evidence.split()))
    return replace(row, phase="P24", gap=note, evidence=evidence,
                   implementation="已实现" if verified else row.implementation,
                   verification="已验证" if verified else row.verification)


def command_lines(rows):
    key = {(row.group, row.name) for row in rows}
    matches = defaultdict(list)
    with (ROOT / "docs/p24/p24-cli.csv").open(newline="") as f:
        for record in csv.DictReader(f):
            for word in dict.fromkeys(shlex.split(record["arguments"])):
                pair = record["tool"], word
                if pair in key:
                    matches[pair].append(record["case"])
    if matches.keys() != key:
        raise ValueError(f"CLI flags missing runtime cases {key - matches.keys()}")
    for i, row in enumerate(rows):
        cases = matches[row.group, row.name]
        note = "同一原版程序切换动态库，核对退出码、标准输出、错误流及生成文件。用例 " + "、".join(cases) + "。"
        proof = "benchmarks/c-api/p24/cli.py docs/p24/p24-cli.csv"
        if any(name.startswith("backend-") for name in cases):
            note += "缺插件时退出 5。装入同一原版插件后核对四组质量、尺寸、压缩载荷及交叉回读。"
            proof += (" benchmarks/c-api/p24/cli_plugins.py docs/p24/p24-cli-plugins-x86_64.csv"
                      " docs/p24/p24-cli-plugins-aarch64.csv")
            if row.name == "--jpeg":
                note += "质量 20 的量化表触发原版读取 2/0，FFmpeg 可解码。"
        if (row.group, row.name) == ("heif-thumbnailer", "-h"):
            note += "按原版行为显示用法后退出 1。"
        rows[i] = latest(row, note, proof, verified=True)


def javascript(rows):
    for i, row in enumerate(rows):
        if not row.kind.startswith("JS "):
            continue
        if row.kind == "JS 成员":
            check = "核对错误对象字段。" if row.group == "heif_error" else "按原版头文件核对枚举值及适用的导出别名。"
        elif row.kind == "JS 类型":
            check = "通过返回对象核对错误类型。" if row.name == "heif_error" else "检查导出类型，核对句柄或枚举的使用位置。"
        elif row.group in {"HeifImage", "HeifDecoder"}:
            check = "原版调用方式覆盖多图、透明、失败回调和释放，检查克隆对象寿命。"
        else:
            check = "原版客户端检查函数及对应别名，核对版本、项目查询、图像与释放。"
        rows[i] = latest(row, "Embind 在 Node、Chromium 和 Firefox 运行同一份脚本。" + check +
                         "浏览器包采用原版默认 HEVC 配置，AV1 缺解码器返回 11/6003。",
                         "bindings/browser/bind.cc bindings/browser/client.js bindings/browser/lifetime.js "
                         "docs/p24/p24-browser.csv docs/p24/p24-node.csv", verified=True)


def interfaces(rows):
    for i, row in enumerate(rows):
        if row.name == "heif_context_add_tiled_image":
            rows[i] = latest(row, "实验构建创建 tili，支持二维和最多 8 个附加维度。按维度乘积计费，"
                             "原有 XY 调用访问默认切片，heif_rs 扩展按完整坐标取放。",
                             "crates/heif-capi/include/heif_rs_tiling.h benchmarks/c-api/p24/slices.c "
                             "docs/p24/p24-slices.csv docs/p24/installed.csv benchmarks/c-api/p24/installed.py",
                             verified=True)
            continue
        if row.kind not in {"C 函数", "C 数据"}:
            continue
        # All stable calls have a row per target. Keep the original semantic
        # evidence and phase for calls whose implementation did not change.
        evidence = "docs/p24/desktop.csv benchmarks/c-api/p24/desktop/run.py " + row.evidence
        rows[i] = replace(row, evidence=evidence)
        if row.name in {"heif_context_write", "heif_context_write_to_file"}:
            rows[i] = latest(rows[i], row.gap + " 已读文档默认沿用原版 4/0。开启 WITH_IMPORTED_WRITEBACK 后"
                             "可保存编辑，验证短写、失败重试、压缩头与公开样本。",
                             "docs/p24/p24-write.csv docs/p24/p24-deflate.csv docs/p24/p24-public-write.csv "
                             "docs/p24/installed-public.csv docs/p24/installed.csv benchmarks/c-api/p24/installed.py")
        if row.name in {"heif_track_encode_sequence_image", "heif_track_encode_end_of_sequence",
                        "heif_encoder_set_lossless", "heif_encoder_set_lossy_quality",
                        "heif_encoder_set_parameter_integer", "heif_encoder_set_parameter_boolean"}:
            rows[i] = latest(rows[i], row.gap + " 核对 HEIC 与 AVIF 动画的独立 Alpha 质量及量化范围，"
                             "按相同帧率对照 x265 输出。",
                             "docs/p24/p24-movie-alpha.csv benchmarks/c-api/p24/movie_alpha.c")
        if row.name in {"heif_image_add_decoding_warning", "heif_image_get_decoding_warnings"}:
            rows[i] = latest(rows[i], row.gap + " 补多层警告、严格失败、截断和重试。", "docs/p24/p24-messages.csv")
        if row.name in {"heif_context_encode_image", "heif_decode_image"}:
            rows[i] = latest(rows[i], row.gap + " 另验 AVC、JPEG、VVC、JPEG 2000、HTJ2K 静图插件。",
                             "docs/p24/p24-cli-plugins-x86_64.csv docs/p24/p24-cli-plugins-aarch64.csv")
        if row.name in {"heif_image_handle_decode_image_tile", "heif_image_handle_get_image_tiling",
                        "heif_context_add_image_tile"}:
            rows[i] = latest(rows[i], row.gap + " 实验性 tili 以全零附加坐标作为默认切片。",
                             "crates/heif-capi/include/heif_rs_tiling.h docs/p24/p24-slices.csv "
                             "docs/p24/installed.csv benchmarks/c-api/p24/installed.py")


def formats(rows):
    for i, row in enumerate(rows):
        key = row.kind, row.group, row.name
        prior = row.gap.rstrip("。")
        if key == ("编码", "AVC", "x264"):
            note = prior.removesuffix("，仅限逐行") + "。支持隔行、场序和 fake-interlaced，按原版参数顺序核对 VCL。"
            files = "docs/p24/p24-x264.csv docs/p24/p24-x264-timing.csv docs/p24/p24-cli-plugins-aarch64.csv"
        elif key == ("解码", "AVC", "ffmpeg"):
            note = prior + "。核对实际分离场样本、分片、描述边界新 IDR 后的前导帧和异常同步点回退。"
            files = "docs/p24/p24-fields.csv"
        elif row.group == "uncompressed":
            note = prior.replace("五种交错", "六种交错").replace("缺多 Y 交错与复杂派生图", "复杂派生图另验")
            note += "。补 multi-Y、跨像素多样本块和非字节对齐布局。"
            files = "docs/p24/p24-packed.csv docs/p24/p24-storage.csv"
        elif row.group == "VVC":
            note = prior + "。同一 C++ 客户端检查静图和序列。C 插件与直接编码器的输入位深分开核对。"
            files = "docs/p24/p24-vvc-aarch64.csv docs/p24/p24-vvc-x86_64.csv docs/p24/p24-vvc-depth.csv"
        elif row.group == "HTJ2K":
            note = prior + "。按原点、采样和位深复核无损重建。"
            files = "docs/p24/p24-reversible.csv"
        elif row.group == "JPEG" and row.name == "libjpeg(-turbo)":
            note = prior + "。C 静图插件强制全范围 BT.601。默认输出与保留 NCLX 分别核对。"
            files = "docs/p24/p24-cli-plugins-aarch64.csv docs/p24/p24-cli-plugins-x86_64.csv"
        elif row.group == "AVIF" and row.name == "dav1d":
            note = prior + "。补空间与时间联合分层的操作点选择和按层读取。"
            files = "docs/p24/p24-joint.csv docs/p24/p24-joint-preview.csv"
        elif key == ("编码", "AVIF", "svt-av1"):
            note = prior + "。标称无损和实际无损分开检查，4.3 比 2.3 多 6 组通过。"
            files = "docs/p24/p24-lossless-alt.csv docs/p24/p24-lossless-svt4.csv"
        elif key == ("解码", "HEIC", "libde265"):
            note = prior + "。独立色彩平面 SPS 已解析尺寸。解码器未正确重建，与普通 4:4:4 的色度量化差异分列。"
            files = "docs/p24/p24-separate.csv docs/feature-evidence/README.md"
        else:
            continue
        # Each codec inventory is broader than the exercised plugin path.
        rows[i] = latest(row, note, files)


def apply(tables):
    command_lines(tables["cli"])
    javascript(tables["bindings"])
    interfaces(tables["api"])
    formats(tables["codecs"])
    for i, row in enumerate(tables["config"]):
        if (row.group, row.name) == ("x264", "x264:*"):
            tables["config"][i] = latest(
                row, "按设置顺序传递可信参数。覆盖隔行、场序、fake-interlaced、重复覆盖和重置。"
                     "64 组中 52 组切片一致，12 组双方拒绝。显式指定帧率时核对 VUI。",
                "docs/p24/p24-x264.csv docs/p24/p24-x264-timing.csv")
