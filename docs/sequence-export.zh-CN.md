# P10.20　HEIC 与 AVIF 动画的播放器导出

**从共同同步点起播的连续动画，优先复制压缩包并展开有限循环。** 如果剪辑从预测帧开始，同时要求 libheif 和 Chromium 只读出剪辑内的帧，选择无损重编码。需要空白段时必须向播放端保留编辑列表，先确认目标播放器能执行这些编辑。

[58 份导出结果](sequence-export.csv) · [16 份显式透明合成](sequence-export-alpha.csv) · [公开原件清单](../benchmarks/sequence/player-samples.csv) · [前期播放器对照](sequence-players.zh-CN.md)

## 如何选择

| 目标 | 导出方式 | 实测边界 |
|---|---|---|
| 原版 libheif 读取颜色和 Alpha | `VisualHandler::Picture`，即 `pict` | 选无编辑列表的输出。原版 1.23.7 在本组 `vide` 文件中只返回颜色 |
| GStreamer 默认 `playbin` | `VisualHandler::Video`，即 `vide` | 自动播放 29/29 份视频轨的颜色，未自动合成独立 Alpha。29 份纯 `pict` 均无可播放流 |
| Chromium 的 AVIF 图像解码 | `pict` 或 `vide`，不依赖编辑列表 | WebCodecs 对全部 20 份无编辑 AVIF 正确返回帧数、尺寸、时间和画布 Alpha。本构建不支持 `image/heic` |
| 需要透明画面的应用 | 读取颜色和 `auxv` 后显式合并 | FFmpeg `alphamerge` 和 Rust 解码接 GStreamer `alphacombine` 分开验证。不能只凭轨道存在判断播放器已经合成 Alpha |
| 必须保留前导或空白 | 显式设置 `allow_edits: true` | FFmpeg 能裁掉这批单段前导，但部分中间空白导致多帧。原版和 Chromium 可能交付隐藏帧 |

## Rust 调用

以下代码假定 `bytes` 为输入文件，调用方返回 `Result`。单一主轨用 `parse`，多轨输入用 `parse_track` 指定目标。需要兼容[旧式 AVIF 透明轨](sequence-legacy-alpha.zh-CN.md)时，显式选用 `AvifTrack::parse_with_legacy_alpha`。

```rust
use heif_core::{AvifTrack, PlayerExportOptions, VisualHandler};

let track = AvifTrack::parse(&bytes)?;
let output = track.export_for_player(PlayerExportOptions {
    handler: VisualHandler::Video,
    max_plays: Some(2),
    ..Default::default()
})?;
std::fs::write("expanded.avif", &output.bytes)?;
```

HEIC 将解析入口换为 `heif_core::HeicTrack`。默认输出 `pict`，展开原文件声明的所有有限轮次。`max_plays` 包含第一轮，限制轮数但不会给单轮文件增加重复。无限循环没有上限时返回错误。输出以单轮表示，`output.plays` 记录实际展开的原轮数，`frames` 为可见帧数，`preroll` 为每轨额外物理样本数，`edits` 为非循环编辑条数，`media_bytes` 统计颜色和 Alpha 的压缩内容。

默认禁止依赖编辑列表。启用 `allow_edits` 后，前导写为解码输入，空白写为空编辑，不用停帧或黑帧替代。如果希望去掉前导，又不接受隐藏帧外露，可以在 `heif-avif` 或 `heif-heic` 启用 `encode` 特性，调用以下方法。

```rust
use heif_core::VisualHandler;

// 轨道 ID 0 选第一条主视觉轨。最后两个参数为线程数和最大播放轮数。
let result = heif_avif::SequenceEncoder::export_lossless_for_player(
    &bytes, 0, VisualHandler::Picture, 1, 2,
)?;
std::fs::write("visible.avif", result)?;
```

HEIC 对应 `heif_heic::SequenceEncoder`。按显示顺序解码和重编码每个可见帧，保留原生 YUV、Alpha、预乘关联和时长，所有帧独立编码。重编码不会自动启用。输入需为编码器支持的固定布局。开头、中间或末尾有空白一律返回错误。无损指解码平面一致，压缩字节和文件大小会变化。

两条路径都省略独立封面、缩略图、其他主轨和无关定时元数据。无损重编码遇到音轨或所选组带深度轨时拒绝导出。直接重封装自 [P10.21](sequence-joint.zh-CN.md) 起还能保留独立音轨、深度与固定标定。下文的 58 份播放器结果仍按 P10.20 的样本集统计。

## 同步点与前导

[重封装实现](../crates/heif-core/src/sequence/export.rs)按显示时基计算逐帧时长，保留变速和不完整末轮。支持稳定颜色声明的正向播放和独立起点上的多描述切换。重排时检查所有视觉轨的解码依赖。见 [P10.23 变尺寸、跨包 AV1 瓦片和 HEVC 非输出样本](sequence-remux.zh-CN.md)。倒放仍拒绝直接重封装。

- 每条轨先看 `stss`，再检查 AV1 序列头和显示关键帧头，或 HEVC 的 IDR 首切片与 NAL 边界。CRA 不单独作为起播保证。头部检查不能代替完整解码。
- 每段不连续的取样从各视觉轨最近的共同起点开始。保留每轨自己的有效同步标记，错误声明不能使预测帧变成独立帧。找不到共同起点就拒绝。重用压缩数据时，保留 `auxl`、`prem`、各轨配置及原有 `nclx` 的有无。
- 先计算存储计划，再复制数据。默认压缩内容上限 256 MiB，包括重复片段、隐藏的依赖帧、颜色、Alpha、深度、标定和音频，不含容器开销。每轨最多 100 万个物理样本，编辑列表最多 1,024 项。上限不代表进程峰值内存。
- 起点对照将两个独立 6 帧段连接，第二段从样本 6 开始。`restart` 两轨都能从 6 重启，重复两次无需前导。`false-sync` 把两轨的第二个声明移到预测帧 3，实际回退到 0，两轮各保留 3 帧前导。`unshared` 只移动 Alpha 的声明，从样本 6 剪辑时两轮各保留 6 帧前导。三个控制只改变片段或同步表，压缩包逐个核对。

## 实际播放结果

Linux x86-64，libheif 1.23.7、FFmpeg 7.1.5、GStreamer 1.26.2、Chromium 156.0.8078.79。7 份公开来源中，取 `anim.heic` 和 Netflix `alpha_video.avif` 生成受控片段，另取 5 份 AVIF 验证有限、无限和旧式透明轨。所有方案分别写 `pict` 和 `vide`，总计 58 份输出、574 个可见帧。额外合成对照复用其中的方案，不重复计数。

| 对照项 | 结果与判定 |
|---|---|
| Rust 1 线程和 4 线程 | 58/58。按源样本号独立计算预期，再比对物理样本号、帧序、PTS、时长和原生平面。重封装另核对 FFprobe 包摘要、同步表和两轨配置 |
| 无编辑列表 | 30 份共 358 帧。原版的颜色与帧时长、FFmpeg 的颜色及已有的辅助平面全部一致。原版读出 12 份透明 `pict` 的 Alpha，未读出 12 份透明 `vide` 的 Alpha |
| 保留编辑列表 | 28 份中有 20 份含隐藏输入，原版交付额外帧。另 8 份仅有空白，原版帧时长接口无法证明绝对 PTS。Chromium 的 14 份 AVIF 中 10 份多帧、4 份时序不同 |
| FFmpeg | 50/58 份的颜色和时间一致。8 份含中段空白的输出多帧，辅助轨也有相同差异。按轨读出两个平面与实际合并另行统计 |
| GStreamer `playbin` | 29 份 `vide` 均正确交付颜色和运行时间，包括两轮组合剪辑。输出为 I420，无法据此判断透明度 |
| Chromium | AVIF 用 `ImageDecoder` 逐帧解码，再用 `OffscreenCanvas` 比对 Alpha。允许 1 微秒时间取整差。未将浏览器 RGB 与原生 YUV 直接比较。24 份 HEIC 标记为不支持，未算作通过 |

`star-animated-8bpc-10-repetition.avif` 的 10 次重复加首轮共 11 轮，展开后 55 帧，文件从 5,894 增至 54,699 字节。无限循环星形显式截为 3 轮。旧式透明星形转为标准 `pict` 和带类型的 `auxv` 后，原版读出全部 5 帧 Alpha。

### 文件大小

同一输入、同一组可见帧按字节比较，两种主轨标识的大小相同。截取原件的前 6 帧作为单轮对照，不用含未选中样本的整份源文件作分母。

| 方案 | AVIF 字节 | HEIC 字节 |
|---|---:|---:|
| 前 6 帧一轮 | 2,402 | 7,137 |
| 同段展开为两轮，共 12 帧 | 3,618 | 12,911 |
| 从下标 3 起取 6 帧，保留 3 帧前导 | 2,633 | 9,024 |
| 同样 6 帧，无损重编码移除前导 | 5,255 | 77,179 |
| 从下标 3 起取 6 帧，重复两轮，保留前导 | 4,032 | 16,637 |
| 同样 12 帧，无损重编码移除前导 | 9,369 | 153,007 |

原包展开一轮到两轮，压缩内容恰好翻倍。实际文件分别增加 1,216 和 5,774 字节。无损裁切的体积代价依赖图像内容，不能将这两段的比例推广到所有动画。

### 透明度

[合成脚本](../benchmarks/sequence/export_alpha.py)核对同一批颜色和单色平面，逐帧比对原生字节。FFmpeg 明确将第二轨绑定为 Alpha，`alphamerge` 输出 YUVA420P。12/16 组一致，组合空白与循环的 4 组各输出 18 帧，预期 12 帧。另一路由 Rust 负责解复用、轨道关联和解码，[GStreamer 应用管线](../benchmarks/sequence/gst_alpha.py)通过两路 `appsrc` 和 `alphacombine` 得到 A420，16 组共 168 帧的颜色、Alpha 和时间全部一致。该应用管线只对这两组对齐的 8 位测试片段验证，未做屏幕显示或背景混合测量。

## 复跑

按 [README](../README.md) 准备原生依赖与 Cargo 离线缓存，另需 FFmpeg 和 FFprobe、[P10.18 的 GStreamer 环境](sequence-players.zh-CN.md)、`appsrc`、`alphacombine`、Chromium 和 Python Playwright。脚本使用公开清单与 SHA-256 校验文件。移除 `--fetch` 可在已有输入目录离线复跑。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo test --locked -p heif-core --test sequence_writer -- export::
cargo test --locked -p heif-avif -p heif-heic --features encode --lib -- player::tests
python3 benchmarks/sequence/export.py --data target/sequence-players/data --fetch --check
python3 benchmarks/sequence/export_alpha.py --data target/sequence-players/data --fetch --check
```

结果默认在 `target/sequence-interop/`。工具和编码器版本可能影响播放、字节数和范围标记，其他构建可去掉 `--check` 查看独立结果。原件和导出文件不入库。

[106 份 HEIC](heic-public.zh-CN.md) 和 [251 条 AVIF](avif-official.csv) 的 12 张公开集与时序表共 1,910 行，与 [P10.19](https://github.com/lgdu/libheif-rs/commit/c3615560ec558fc068f45a200b31f50b320fd43b) 逐字节一致。HEIC 中 101 份静图的 202 个输出相同，另 5 份为控制输入。AVIF 主图 247 条一致、1 条仅 Rust 可读、3 条双方拒读。11 条 AVIF 动画的 314 帧包含已知负例的可读首帧。
