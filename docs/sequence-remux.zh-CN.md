# P10.23　跨样本 AV1 瓦片、变尺寸重排与 HEVC 非输出样本

[逐文件结果](sequence-remux.csv) · [Rust 样本生成与跳转核对](../benchmarks/sequence/remux.rs) · [播放器对照](../benchmarks/sequence/remux.py) · [兼容性矩阵](compatibility.zh-CN.md)

**保留原始码流时选 `export_for_player`。目标播放器会显示隐藏的 HEVC 参考图时，连续的视觉时间轴可选 `export_lossless_for_player`。** 后者重新编码可见帧，保留原生分辨率和 Alpha，文件可能变大。面向本次测试的 GStreamer `playbin` 时选 `VisualHandler::Video`。图像阅读器仍可使用 `Picture`。

## 如何调用

```rust
use heif_core::{AvifTrack, HeicTrack, PlayerExportOptions, VisualHandler};

let options = PlayerExportOptions {
    handler: VisualHandler::Video,
    max_plays: Some(1),
    allow_edits: true,
    ..Default::default()
};
let output = AvifTrack::parse(&avif)?.export_for_player(options)?;
let hevc = HeicTrack::parse(&heic)?.export_for_player(options)?;

// 若播放器忽略 HEVC 非输出标记，启用 heif-heic 的 encode 功能后可显式选择无损导出。
let visible = heif_heic::SequenceEncoder::export_lossless_for_player(
    &heic, 0, VisualHandler::Video, 1, 1,
)?;
```

`allow_edits` 会允许导出需要编辑列表的前导、空白和剪辑音频。直接重封装仍可能包含不可见图像及选区外的音频，不能用于删除敏感内容。无损导出不会自动丢掉音频、深度或空白段，遇到这些输入会返回错误。

## 三种边界

- **AV1 瓦片**。官方 libavif 样本 [poc_b_506387278.avif](https://github.com/AOMediaCodec/libavif/blob/main/tests/data/poc_b_506387278.avif) 的第二幅画面的帧头和首组瓦片在第一个样本末尾。两个包从 5,000 和 16,000 字节变为 4,976 和 16,024 字节。两包拼接后逐字节不变，`av1C` 配置没有重复写入。导出按调整后的包长检查字节预算。延续包不作为独立同步点。只移动同一描述中两个可明确分割的帧头及瓦片组，孤立延续包、混杂的后续帧和跨描述拼接仍会失败。完整瓦片覆盖由解码器验证。
- **尺寸切换**。保持轨道画布，在 `stsd` 和 `stsc` 中保留各段原生尺寸及描述编号。测试按 64×64、96×64、64×64 切换，每段 6 帧。所有视觉轨各自含完整序列头、单帧 OBU 且每个样本都是独立同步关键帧时，AV1 可按显示顺序复制。HEVC 保留解码顺序及 B 帧的参考关系。切换必须位于独立起点，重排不得跨越描述边界。直接导出要求同一轨道的颜色声明稳定。无损导出按尺寸重启编码器，只有相同的配置记录和尺寸才复用描述。
- **HEVC 非输出**。`SequenceWriter::push_non_output_sample` 写入 `ctts` v1 的 `−2³¹`。它占用物理样本和解码刻度，显示时长为零。`composition_time` 和 `run_frame_index` 对该样本返回 `None`。解码器仍提交该包，按样本标签排除返回的非输出图像。物理槽位、显示帧与编辑时间分开计算，帧号和时间戳跳转只返回可见图像。辅助轨应保留对齐的非输出槽位。`ctts` v0 的最高位仍表示正偏移，AV1 不借用 HEVC 标记。

## 实际播放结果

Linux x86-64，libheif 1.23.7、FFmpeg 7.1.5、GStreamer 1.26.2。两份公开输入按 SHA-256 固定，其余 5 组为可复现的合成样本。每一组都写 `pict` 和 `vide`。下表给出**直接重封装**的单份结果。原版核对原生像素和帧时长，未用它推断 PTS。FFmpeg 和 GStreamer 另核对 PTS。

| 场景 | 物理包 / 可见帧 | libheif | FFmpeg | GStreamer `vide` |
|---|---:|---|---|---|
| AVIF 跨样本瓦片 | 2 / 2 | 一致 | 一致 | 一致 |
| AVIF 变尺寸独立重排 | 18 / 18 | 一致 | 一致 | 一致 |
| HEIC 变尺寸 B 帧 | 18 / 18 | 一致 | 一致 | 一致 |
| HEIC 未来参考帧不显示 | 6 / 5 | 输出 6 帧 | 严格模式报 DTS 回退 | 5 帧，画面和时间有差异 |
| HEIC 连续及间隔非输出 | 6 / 3 | 输出 6 帧 | 输出 6 帧 | 3 帧，画面和时长有差异 |
| HEIC 变尺寸及非输出 | 18 / 15 | 输出 18 帧 | 输出 18 帧 | 15 帧，画面和时间有差异 |
| [Nokia C041](https://nokiatech.github.io/heif/content/conformance/C041.heic) 非输出前缀 | 9 / 8 | 输出 9 帧 | 一致 | 8 帧，画面和 PTS 一致，时长有差异 |

- **直接重封装**共 14 份、154 个物理包、138 帧。原版和 FFprobe 读出的压缩包均与预期一致。Rust 的原生平面、PTS、帧时长和播放总长全部匹配。原版能按预期显示 6 份，FFmpeg 为 8 份，GStreamer 的 7 份 `vide` 中有 3 份画面与时间全部匹配。
- **仅重编码可见帧**覆盖 5 组合成输入的 10 份输出、118 帧。原版与 FFmpeg 全部匹配。GStreamer 的 5 份 `vide` 全部匹配。两种导出方式下，GStreamer 对 12 份 `pict` 都未自动发现可播放的视频流。
- **C041** 的时间轴包含 800 ms 可见画面和 1,200 ms 尾部空白。将原有编辑拆成独立空白段会导致 FFmpeg 再放一遍相同的 GOP。导出保留单段写法，FFmpeg 恢复为 8 帧。无损路径不填充空白，因此该样本只测直接重封装。
- **判断依据**。公开帧摘要来自[官方 AVIF 对照](avif-sequence.csv)和 [HEVC 重排对照](heic-reorder.csv)。合成图由独立的 Python 公式计算预期原生平面。每份输入和输出均在 1、4 线程下核对单编码格式解码器与通用解码器，另按每个帧号和帧末时间戳跳转并核对后继。FFmpeg 关闭自动缩放，使用 `framehash` 与 `-xerror`。`dts-error` 表示 FFmpeg 输出到 framehash 时因非单调 DTS 停止，不代表 HEVC 解码器只解出了 5 幅图像。GStreamer 通过默认 `playbin` 读取实际缓冲区，时间比较容许 1 ns 取整差异。
- **历史回归**。106 份公开 HEIC 和 251 条官方 AVIF 路径的 12 张历史结果表共 1,910 行，与 P10.22 一致。HEIC 中 101 张静图的 202 项像素检查一致，另 5 份是序列、异格式和损坏对照。AVIF 主图 247 份一致、1 份仅 Rust 可读、3 份双方拒读。完整清单和复跑入口见 [HEIC](heic-public.zh-CN.md) 与 [AVIF](avif-sequence.zh-CN.md)。

## 复跑

使用 [P10.21 的播放器依赖](sequence-joint.zh-CN.md)、[官方 AVIF 样本目录](../benchmarks/avif-gain/README.md)和 [HEVC 重排样本目录](heic-reorder.zh-CN.md)。不需要将媒体加入仓库。下例使用默认目录。其他版本的播放器可省略 `--check` 生成本机结果。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo test --locked -p heif-core --test sequence_writer -- export::
cargo test --locked --workspace --all-features -- player::tests::
python3 benchmarks/sequence/remux.py --avif target/avif-iso/official \
  --heic target/heic-public/data --check
```

[边界处理](../crates/heif-core/src/sequence/packets.rs) · [时间轴](../crates/heif-core/src/sequence/composition.rs) · [重封装](../crates/heif-core/src/sequence/export.rs) · [无损导出](../crates/native/player.rs)
