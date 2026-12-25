# P10.18　HEIC 与 AVIF 动画在外部播放器中的表现

> 本页和原有 CSV 记录默认严格入口。[P10.19 兼容入口](sequence-legacy-alpha.zh-CN.md)另行验证了旧式 AVIF 的 5 帧颜色与透明度，保留这里的拒读记录作为对照。

**公开原件中，Rust 和 libheif 1.23.7 都完整读回 11/12 份。** 剩余一份旧式 AVIF 的透明轨缺少类型声明，Rust 拒读，原版只返回颜色。28 份双轨重封装在 Rust 上均通过。FFplay 7.1.5 和 GStreamer 1.26.2 `playbin` 对中间空白和循环的处理不同。

[逐轨结果](sequence-players.csv) · [原件来源、长度和 SHA-256](../benchmarks/sequence/player-samples.csv) · [对照程序](../benchmarks/sequence/players.py) · [兼容性矩阵](compatibility.zh-CN.md) · [开发计划](roadmap.zh-CN.md)

[P10.20 播放器导出](sequence-export.zh-CN.md)提供实际导出 API，分别测量物理循环、保留前导和无损重编码，并核对透明平面。

## 公开原件

共 6 份 HEIC 和 6 份 AVIF，其中 9 份双轨，3 份单轨。与原有公开库有重合，不累加到 357 条回归路径中。连拍、公开测试向量和人工改写的编辑列表分别统计。未找到同时自带中间空白、非零剪辑起点和循环的相机原件。

| 来源 | 文件 | 轨道与观察 |
|---|---|---|
| [Nokia](https://nokiatech.github.io/heif/gallery.html) | `bird_burst`、`rally_burst` | 90、60 帧连拍。640×360 主轨和 128×72 缩略图各自逐帧核对，跳过独立静图 |
| Nokia 一致性样本 | C031、C032、C048 | 每轨 8 帧，依次为图像加视频、图像加缩略图、两条图像轨。C031 两轨像素相同，单看输出无法判定自动选轨 ID |
| gen2brain | `anim.heic` | 17 帧颜色与独立透明轨 |
| AOMedia | Netflix `alpha_video.avif`、libavif `colors-animated-8bpc-alpha-exif-xmp.avif` | 48 帧双轨和 5 帧双轨无限循环 |
| Chromium | `star-animated-8bpc-*` 的 3 份重复播放原件 | 每轮 5 帧，播放总轮数为 2、11 和无限。前两份分别输出 10、55 帧，无限循环观察 3 轮 |
| Chromium | `star-animated-8bpc-with-alpha.avif` | 5 帧，第二轨使用 `pict` 和 `tref/auxl`，没有轨道级 `auxi`。静图的 `auxC` 不能证明动画轨的用途 |

按 ID 选取每条主图、视频或缩略图轨，Alpha 跟随颜色核对。12 个文件得到 17 条结果。Rust 单线程和 4 线程各交付 508 帧，与独立时间表及 FFmpeg 未剪辑解码的原生平面一致。原版在同样的 16 条可读轨道上，帧序、时长和像素一致。旧式 AVIF 复现 `reject-auxl` 与 `color-only/exact`。FFmpeg 可分开解码两条物理轨，这只说明能取出各自的像素。

FFmpeg 和 FFplay 在 4 份声明重复播放的原件中均只交付首轮。GStreamer 自动播放 12 次，只有含 `vide` 的 C031 交付视频，其余 11 次 `qtdemux` 报告没有可播放流。一个文件只记录一次自动播放结果，其他轨道的 `playbin` 列留空。

## 两条真实压缩轨上的受控实验

取 `anim.heic` 与 `alpha_video.avif`，每个源分别写 `pict` 和 `vide`，均附带 `auxv`。由 [Rust 写入程序](../benchmarks/sequence/player.rs) 从源轨取压缩包，用 `SequenceWriter`、`SequenceEditList` 和 `SequenceMuxer` 写出。检查两条轨的 FFprobe 包 SHA-256、样本顺序、时基和时长。输出不保留独立静图。没有重编码，也不以黑帧或重复上一帧替代空白。每个源只用一种固定帧时长，HEIC 为 80 ms，AVIF 为 40 ms。

| 方案 | 期望，样本下标从 0 起 | Rust | libheif 的 `pict` | FFmpeg 和 FFplay | GStreamer 的 `vide` |
|---|---|---|---|---|---|
| `plain` | 原始一轮，HEIC 17 帧、AVIF 48 帧 | 一致 | 一致 | 一致 | 一致 |
| `start` | 从样本 3 取 6 帧，首个 PTS 为 0 | 一致 | 全轨 | 一致 | 一致 |
| `leading` | 空 3 个帧时长，再播前 6 帧 | 一致 | 全轨 | 一致 | 一致 |
| `middle` | 0–2，空 3 个帧时长，3–5 | 一致 | 全轨 | 9 帧，无空白 | 6 帧，保留空白 |
| `loop` | 0–5 播两轮，12 帧 | 一致 | 全轨 | 6 帧 | 6 帧 |
| `expanded` | 显式存储 0–5 两遍，无循环标记 | 一致 | 一致 | 12 帧 | 12 帧 |
| `combined` | 空 2，播 2–4，空 2，播 8–10，共两轮 | 一致 | 全轨 | 8 帧 | HEIC 6 帧，AVIF 5 帧 |

- Rust 在 28 个派生文件上每种线程数各验证 346 帧。中间空白在 HEIC 中长 240 ms，在 AVIF 中长 120 ms。非零媒体起点不会自动产生开头空白。
- 原版在 14 份 `pict` 中 4 份完整一致，另 10 份输出全部物理帧。14 份 `vide` 均未交付 Alpha。单独核对颜色可复现与 `pict` 相同的帧数行为。原版公开逐帧接口提供帧时长，无法直接核对绝对 PTS。
- FFmpeg 和 FFplay 各有 16/28 份与各自的预期一致。GStreamer 对 14 份 `pict` 均未交付视频，`vide` 有 10/14 份一致。FFplay 与 GStreamer 仅验颜色，无法据此声称播放器正确合成了透明度。
- 短循环面向上述视频播放器时，可以将独立起播的一段显式写两遍并选用 `vide`。两次均须能独立解码。这样会重复存储该段的压缩数据，不能表示无限循环。这里的 `loop` 文件还保留了未选中的源样本，不能用两列文件大小推算重复存储开销。需要原版读取透明度时优先保留 `pict`。库的默认封装行为未改。

## 测量方法

在 Linux x86-64 上用 libheif 1.23.7、libde265 1.1.3 和 dav1d 1.5.1。仅将 Rust 端的 HEVC 解码库换为 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) 复跑，45 条结果逐字节一致。

1. FFprobe 在忽略编辑时按轨道 ID 和样本数排除静图。FFmpeg 读取未编辑的 8 位 I420 与单色平面，生成逐帧 SHA-256。Python 用有理数独立计算选段、帧号、空白、循环和每轮时长。Rust 除像素和时间外还校验物理样本号、轮号和轨道声明。无限循环的观察上限为 3 轮。
2. 原版以明确轨道 ID 和 `ignore_sequence_editlist=false` 读取，必须实际取得 Alpha 平面。缺少 Alpha 时额外读一次颜色。FFmpeg 对照用默认编辑处理、`-copyts`、`-fps_mode passthrough` 和 `framehash`，按轨道核对颜色与单色平面。
3. FFplay 用 `-vst` 选择动画流、禁止丢帧，以无窗口 SDL 运行。`showinfo` 提取视频滤镜收到的原生画面校验和、PTS 和时长。先确认源帧间没有校验和碰撞。此项不代表自动选轨、屏幕刷新或最终显示效果。
4. [GStreamer](../benchmarks/sequence/gst_player.py) 使用 `playbin` 自动选流、时钟同步的 `appsink` 和原始 I420。逐行排除 stride 填充后计算 SHA-256，以段映射后的 running time 检查时间，允许 1 ns 舍入。只在收到明确的解复用错误时记录 `no-stream`。其他无响应会使检查失败。两个播放器都没有由脚本主动跳转或循环。
5. CSV 的时间单位为秒。`empty_seconds` 是每轮计划空白总量，`*_first` 是首帧时间，`*_inner_gaps` 是整次观察中相邻帧之间的累计空白，不含开头。`count` 优先标记帧数差异，不表示其余帧均正确。`exact` 仅覆盖该工具能测量的字段。`color-only/*` 单独报告没有 Alpha 时的颜色结果。

## P10 全阶段复跑

以 [P10.17](https://github.com/lgdu/libheif-rs/commit/e2d8e5cd57199ac2c9c9b59b77a371c7e3712594) 为基线，12 张公开集与时序表共 1,910 行，16 张专项表共 1,294 行，均逐字节相同。保留已知差异与负例，基线一致不等于全部文件可解码。

| 范围 | 本次核对 |
|---|---|
| [106 份公开 HEIC](heic-public.zh-CN.md) 和 [251 条官方 AVIF 路径](avif-official.csv) | HEIC 101 份静图的 202 个输出一致，另有 5 份控制输入。AVIF 主图 247 条一致，1 条仅 Rust 读出，3 条双方拒读。另验 19 条 Alpha 精度记录 |
| P10.1–4 | [AVIF 动画](avif-tracks.csv) 11 条路径、314 帧、330 个跳转、11 次延迟重放、9 组编辑，包含一个只接受首帧的负例 |
| P10.5–7 | [HEIC 逐帧](heic-sequence.csv) 24 帧，[跳转](heic-seek.csv) 550 个位置，另验 36 个辅助轨位置和 [118 个重排位置](heic-reorder.csv) |
| P10.8–10 | [96 组序列编码](sequence-encode.csv)、3 段公开重编码、96 组 B 帧封面、48 组 GOP 扫描、3 段公开封面、[80 组开放 GOP](sequence-open-gop.csv) 和 45 组分层边界 |
| P10.11–14 | [166 组辅助轨](sequence-auxiliary.csv)、[144 组编辑](sequence-timeline.csv)、[54 组多轨](sequence-tracks.csv)、[126 组动态切换](sequence-dynamic.csv)、[19 条公开动画路径](sequence-dynamic-public.csv) |
| P10.15–17 | 144 组静图集合与深度、2 份公开深度样本、[228 组区域与蒙版](regions.csv)、[40 组注释与附加数据](annotations.csv)。额外开启原版非压缩组件支持验证 GIMI 组件 |

## 复跑

按[构建说明](../README.md)准备原生依赖和 Cargo 离线缓存。另需 FFmpeg、FFprobe、FFplay 7.1.5，系统 Python 3 的 PyGObject、Gst、GstApp 和 GstVideo 绑定，以及 GStreamer 1.26.2 的 `playbin`、`qtdemux`、`appsink`、`av1dec`、`libde265dec` 插件。播放器版本和选用的解码插件可能影响结果。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 -m unittest discover -s benchmarks/sequence
python3 benchmarks/sequence/players.py --data target/sequence-players/data --fetch --check
```

首次下载按清单校验 12 个文件，后续可去掉 `--fetch`。输出为 `target/sequence-interop/sequence-players.csv`。在其他播放器版本上可去掉 `--check` 生成独立报告。原件和派生文件均不入库。历史阶段的入口见[开发计划](roadmap.zh-CN.md)各批记录。
