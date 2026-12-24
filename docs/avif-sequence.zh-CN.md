# P10 · AVIF 动画轨道和逐帧解码

**Chimera 的 95 帧全部通过。** 以 Netflix 版为三方对照，Rust 分别用 1 和 4 个 dav1d 线程读取 480×270、10 位、4:2:0 的原生平面。每帧的显示时长和可见 Y、Cb、Cr 字节均与 libheif 1.23.7、libavif 1.4.2 一致。三方共用 dav1d 1.5.1，验证范围是容器、时序、解码器状态及像素交付。本轮在 Linux x86-64 验证正确性，未测性能。

## 时基与样本

| 量 | 结果 |
| --- | --- |
| 电影时钟 `mvhd` | 600 刻度/秒，文件声明长度 2,377 刻度 |
| 轨道 `pict` | ID 2，媒体时钟 `mdhd` 为 24,000 刻度/秒 |
| 每帧显示时长 | 1,001/24,000 秒，约 41.7083 毫秒 |
| 第 1 帧与第 95 帧起点 | 0 和 94,094 个媒体刻度 |
| 末帧结束 | 95,095/24,000 秒，约 3.962292 秒 |
| 压缩样本 | 9 个块，95 个样本，共 142,540 字节。首帧为唯一声明的同步帧，42 个样本仅 3 字节 |
| 像素比较 | 每帧 388,800 字节，整段 36,936,000 字节。95 个不同的像素摘要 |

电影时间以整数刻度记录，两种时钟折算后相差 15 个媒体刻度。帧时间线用 `stts` 逐项累加，避免把电影总时长平均分摊给每帧。libavif 直接提供整数 PTS 和时长。libheif 的 `heif_image_get_duration` 返回媒体时长，此处从零累加得到 PTS。三方逐帧检查输出顺序、结束位置、布局和位深，10 位像素放在小端 16 位字的低 10 位，跳过每行填充。比较直接使用原始字节，CSV 保留 SHA-256 方便定位差异。

- [Netflix 版](https://github.com/AOMediaCodec/av1-avif/blob/bf4c18d1f3971069b75e87d6ee469790589f4f09/testFiles/Netflix/avis/Chimera-AV1-10bit-480x270.avif)含 `pitm`。原版同时使用 `heif_track_decode_next_image` 和独立打开的 `heif_track_get_next_raw_sequence_sample`，分别验证逐帧像素和各样本的压缩字节、长度与时长。
- [Android 版](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/android_jni/avifandroidjni/src/androidTest/assets/animated_avif/Chimera-AV1-10bit-480x270.avif)缺少 `pitm`。原版 libheif 在打开文件时返回 `No 'pitm' box`。Rust 的显式动画入口与 libavif 的 `AVIF_DECODER_SOURCE_TRACKS` 在原文件上直验 95 帧。另核对两份 Chimera 的 `av1C`、时基、同步标记、每个样本的时间与压缩数据均相同。与原版的关联依据是 Netflix 版，两个文件都未修改。
- 官方 `colors-animated-8bpc.avif` 另测 150×150、8 位、5 帧，三方时长和像素相同。两个独立时间线的 [100 行记录](avif-sequence.csv)均含原始样本和像素摘要。帧序号从 0 开始。
- 另按[上游变帧率测试](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vfr_durations.cc#L197-L216)用 libheif 和 libaom 生成 64×64 的三帧灰阶 AVIF。时基 90,000，三方的起点均为 0、100、350，时长均为 100、250、400。此项验证了帧与时长的对应关系，尚缺转换为 RGB 后的时长断言。合成文件不计入官方样本。

## 使用方式

```rust
fn read_frames(bytes: &[u8]) -> Result<(), heif_avif::DecodeError> {
    let decoder = heif_avif::SequenceDecoder::with_threads(bytes, 4)?;
    let timescale = decoder.track().timescale;
    for frame in decoder {
        let frame = frame?;
        println!("{}  {}+{} / {}  {} bytes",
                 frame.index, frame.pts, frame.duration, timescale, frame.image.bytes.len());
    }
    Ok(())
}
```

只需要时间线或压缩数据时可用 `heif_core::AvifTrack::parse(bytes)?.samples()`。索引借用输入文件。`SequenceDecoder::new` 默认单线程，`with_threads` 接受 1 至 64。解码器在所有帧间复用一个 dav1d 上下文和预测参考帧，支持帧间预测及展示已有帧。它逐次交付独立的 `PlanarImage`，调用方可保留或立即释放。读完后持续返回 `None`，解码失败只报告一次错误并停止。

解析器要求单条启用的本地 `pict` 轨、一个 `av01` 描述、方形像素和恒等显示矩阵。支持版本 0/1 的电影、轨道和媒体头，无编辑或单条全长等速编辑，`stts` 时长游程、`stsc` 分块、定长或逐项 `stsz`、`stco` 或 `co64` 以及可选 `stss`。发布索引前检查样本总数、累计时长、顺序、各块边界及 `mdat` 归属。最多 1,000,000 个样本、1,024 个 `mdat`，单个解码包含配置前缀不超过 256 MiB，画面还受库的像素上限约束。

## 回归和剩余范围

[固定清单](../benchmarks/avif-gain/official.json)的 251 条路径对应 242 份内容。[主图回归](avif-official.csv)维持 247 份像素一致、1 份仅 Rust 成功、3 份双方拒读。另有 15 条增益图候选，11 条增益平面及合成均相同，4 条双方拒读。[独立图像项](avif-selection.csv)和显式轨道均单独验收。Android 版的动画可读，默认主图入口依旧拒绝缺失的 `pitm`。

[11 条 avis 路径](avif-tracks.csv)中 3 条完整读完。其余 8 条的限制如下。

| 数量 | 状态与后续工作 |
| ---: | --- |
| 7 | 多轨文件，6 条含 `auxv`，1 条含音轨。当前拒绝自动选轨，未运行多轨参考解码，参考帧数留空。后续按引用选择颜色轨、匹配 Alpha 和深度的时序，并验证重复编辑及音轨共存 |
| 1 | `poc_b_506387278.avif` 的第二个画面跨样本，帧头和末尾图块分离。两套参考库输出两帧。Rust 首帧匹配，第二个画面仍带首个输入包的标记，显式报错并结束。后续需验证跨包出帧、解码延迟和时间分配 |

还未支持分片、重排与非平凡编辑、随机跳转、序列编码、HEIC 轨道或兼容 C ABI。[复跑命令](../benchmarks/avif-gain/README.md#avif-sequence-replay)使用校验过的官方文件和源码包。仓库只保存命令、清单、合成测试代码及核验数据。
