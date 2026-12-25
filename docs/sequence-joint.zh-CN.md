# P10.21　HEIC 与 AVIF 动画的联合导出与自动透明合成

**保留原始媒体时选直接重封装。需要播放器稳定显示透明度时，先在应用中合成 RGBA。** 本次实测中，原版 libheif 只在部分 `pict` 轨交付透明平面。FFmpeg 和 GStreamer 默认播放分轨文件时都没有自动合并 Alpha。

[32 份重封装](sequence-joint.csv) · [10 组单流预览](sequence-preview.csv) · [2 份公开动画](sequence-preview-public.csv) · [上一批循环与编辑列表](sequence-export.zh-CN.md)

## 联合导出

```rust
use heif_core::{HeicTrack, PlayerExportOptions, VisualHandler};

let track = HeicTrack::parse(&bytes)?; // AVIF 使用 AvifTrack
let out = track.export_for_player(PlayerExportOptions {
    handler: VisualHandler::Video, // 默认 Picture，适合图像读取器
    max_plays: Some(2),            // 至多两轮，不额外添加循环
    ..Default::default()
})?;
std::fs::write("joint.heic", &out.bytes)?;
```

[导出器](../crates/heif-core/src/sequence/export.rs)选择一组主画面、透明和深度轨。它保留 `auxl` 和 `prem` 关系，按新轨号重建本项目固定深度标定的 `meta/urim` 与 `cdsc`。不会复制无关定时元数据、其他画面组、封面和缩略图。默认 256 MiB 的 `max_media_bytes` 包含所有轨的媒体内容、重复包、隐藏依赖与标定，不含盒开销。

[音轨复制](../crates/heif-core/src/sequence/write/audio.rs)也可独立调用 `mux.copy_audio_track(&movie, id)?`，需先写入视觉组。P10.21 支持启用、本地、自包含、单描述、无编辑和无轨道引用的 `soun/mp4a` v0，要求有 `esds`。拒绝受保护的 `enca`、外部数据和不支持的剪辑。保留配置、包边界、原时钟与末包时长，重建偏移与音轨头。**每条音轨按自身时间轴复制一次**。视觉循环、播放上限不重复或裁切音频。当时未处理音频预跳与延迟补偿。[P10.22](sequence-audio.zh-CN.md) 增加了多描述音轨、剪辑、编码器延迟和变帧率预览，保留原始音频包。原版测试的 AAC 为 48 kHz、8 个包共 8,192 个采样点。原始视频 5/30 秒，音频长 4 毫秒。

### 重排帧与裁切

- HEVC 保留物理解码顺序。按各轨自己的显示编号写有符号 `ctts`，输入可为 v0 或 v1。每次不连续取样都从各轨共同且可独立解码的同步点开始。剪辑结束于 B 帧时，继续保留其依赖的未来参考，直到所有轨的显示帧都能在现有包内解出。
- 隐藏前导、末尾参考或空白段必须显式允许 `allow_edits: true`。`preroll` 统计每条视觉轨额外保留的样本，包含末尾依赖。`cut` 每轮显示第 1、2 帧（从 0 编号），物理存储 5 帧。两轮共有 4 帧可见、6 帧隐藏，保留 2 段编辑。只剪掉末尾参考的单段编辑也必须保留。
- 本批 AV1 仅在所有视觉轨均为单一配置、每个样本都是同步关键帧、各自含序列头和一个完整帧 OBU 时，直接按显示顺序复制。颜色的 `0,3,1,2`、顺序 Alpha 和深度的 `0,2,1,3` 可独立归位。其他受支持的重排保留解码顺序。[P10.23](sequence-remux.zh-CN.md) 进一步支持在独立起点切换尺寸，按原始码流重组可明确分割的跨包 AV1 瓦片。倒放仍不能直接重封装。
- 本批所有直接导出均不重编码。另一条 `export_lossless_for_player` 会重新编码可见帧，仍拒绝音轨和深度轨。

## 自动合成

```rust
let decoder = heif_sequence::SequenceDecoder::with_track(&bytes, 0, 1, 2)?;
let scale = decoder.timescale();
for frame in decoder.into_rgba8() {
    let frame = frame?;
    // 将 frame.image.rgba 交给播放器。pts 和 duration 的单位都是 1 / scale 秒。
}
```

[逐帧接口](../crates/heif-sequence/src/playback.rs)消费当前位置，随机跳转的结果也可直接调用 `frame.into_rgba8()`。按轨道关联取同步 Alpha，先扩展窄范围覆盖值，再输出非预乘 RGBA8。预乘图解除一次预乘。无 Alpha 时输出全不透明，深度永不替代 Alpha。此接口不做 HDR 色调映射。需要原始精度或深度平面时使用原有的逐帧接口。

### 不支持独立透明轨的播放器

[alpha_playback 示例](../crates/heif-sequence/examples/alpha_playback.rs)把每帧 RGBA 交给 FFmpeg CLI，生成一条 PNG 视频轨的 MOV，或面向浏览器的 APNG。播放端无需选择流或配置合成滤镜。预览会重新编码，本批限定为固定尺寸、恒定帧率、无空白段的 SDR 画面。音频或深度存在时，只有显式传入 `--visual-only` 才能省略它们。示例不覆盖已有文件。

```sh
cargo build --release --locked -p heif-sequence --example alpha_playback
target/release/examples/alpha_playback input.avif preview.mov 1
target/release/examples/alpha_playback joint.heic preview.apng 2 --visual-only
```

## 播放器对照

Linux x86-64。16 种输入分别导出 `vide` 与 `pict`，共 32 份、278 个可见帧。来自 [libavif 样本清单](../benchmarks/avif-gain/official.json)的两份原件为 `colors-animated-8bpc-audio.avif` 和 `colors-animated-8bpc-depth-exif-xmp.avif`。其余是 [64×64 受控片段](../benchmarks/sequence/joint.rs)，使用无损 8 位图像，需要音频时从第一份原件复制。16 份带音轨的输出复用同一段 AAC，其中 14 份同时有 Alpha、深度和固定标定。

| 检查 | 结果 |
|---|---|
| Rust、FFprobe | 32/32。1、4 线程下比对源文件与输出的原生平面、轨道角色、标定、帧序、PTS 和时长。逐包核对压缩内容的 SHA-256 和解码配置。24 份有 Alpha、22 份有深度、20 份有固定标定。另核对 RGBA 的覆盖值和时间，合成灰阶样本还逐像素核对 RGB |
| libheif 1.23.7 | 22 份颜色和时长一致，10 份含 HEVC B 帧的文件报告未解出全部帧。12 份透明 `pict` 中 7 份 Alpha 一致，5 份不完整。12 份透明 `vide` 均未交付 Alpha。单独读深度时 12 份一致，10 份不完整。轨道枚举未列出 `soun` |
| FFmpeg 7.1.5 | 分轨读取的所有图像平面与帧序一致，28 份时序也一致。4 份时序不同，见下文。默认不选轨也不用滤镜，直接请求 RGBA 时，24 份透明文件全部输出不透明画面 |
| GStreamer 1.26.2 | `playbin` 的 16 份 `vide` 中，14 份 I420 颜色和时间一致，1 份时长有差异，1 份少帧。16 份 `pict` 均没有视频输出，其中 8 份仅播放音频、5 份未发现流、3 份报告缺少 `urim` 解码器。没有把 I420 计入透明合成 |
| Chromium 156.0.8078.79 | `ImageDecoder` 和 `OffscreenCanvas` 对 14 份 AVIF 的帧数、尺寸、时间和画布 Alpha 均正确，含 8 份透明输入。浏览器时间允许 1 微秒取整。18 份 HEIC 不支持 `image/heic`，未计为通过 |
| 音频 | 16/16。FFprobe 核对 128 个包的配置、大小、字节与时间戳。FFmpeg 解码的 s16le 和 GStreamer 实际交付的 PCM、格式及时间各自与同一播放器读取原件的结果一致。没有将两个不同解码器的舍入行为等同 |

**时序差异**。HEVC `vfr` 的显示时间点在两个播放器中均正确，但逐帧时长被报告成固定 20 ms，原值为 20、28、12、17、23、20、20、20 ms。`cut` 在 FFmpeg 中 4 帧像素正确，首帧 PTS 为 −40 ms。GStreamer 播放 `vide` 时只交付 20、60 ms 两帧，预期为 0、20、40、60 ms。Rust 保留实际时间，未通过修改源帧时长来消除这些差异。

**单流预览**。[10 组合成片段](sequence-preview.csv)共 88 帧，加上 [2 份公开动画](sequence-preview-public.csv)共 65 帧，合计 153 帧。FFmpeg 和 GStreamer `playbin` 对 MOV 的 RGBA、时间全部一致。Chromium 对 APNG 的画布 Alpha 和时间全部一致，未将画布 RGB 当作原生 YUV 对照。公开的 `anim.heic` 共 17 帧，`alpha_video.avif` 共 48 帧，后者另外对照 [libavif 的窄范围扩展结果](avif-sequence.csv)。

FFmpeg 读回 APNG 时有 11 组逐字节一致。`alpha_video.avif` 的 14,745,600 个像素中，83,534 个完全透明像素的隐藏 RGB 不同，所有 Alpha、非零 Alpha 对应的 RGB 和时间一致。表中记为 `hidden-rgb`，需要保留隐藏颜色时使用 MOV。

## 复跑

按 [P10.20](sequence-export.zh-CN.md) 准备依赖与 [播放器样本](../benchmarks/sequence/player-samples.csv)，另需 GStreamer 的 PNG 与 AAC 解码器、FFmpeg 的 PNG 和 APNG 编码器。使用已按清单校验的本地输入。`--data` 分别指向含 `libavif/tests/data` 的官方根目录和直接存放两份公开动画的目录。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo build --release --locked -p heif-sequence --example alpha_playback
cargo test --locked -p heif-core --test sequence_writer -- export::
cargo test --locked -p heif-sequence --lib -- playback::
python3 benchmarks/sequence/joint.py --data target/avif-iso/official --check
python3 benchmarks/sequence/preview_public.py --data target/sequence-players/data --check
```

[对照脚本](../benchmarks/sequence/joint.py)区分显式分轨解码、默认透明度、[GStreamer 实际输出](../benchmarks/sequence/gst_joint.py)和画布结果。[公开动画检查](../benchmarks/sequence/preview_public.py)单列。不同播放器构建可去掉 `--check` 生成独立数据。结果写入 `target/sequence-interop`，临时媒体不入库。
