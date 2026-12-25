# P10 · AVIF 动画轨道和逐帧解码

**11 条官方 AVIF 动画路径中，10 条完整解码，1 条负例在第二帧按预期报错。** 10 条正例共 313 帧，加上负例的首帧，[逐帧记录](avif-sequence.csv)共 314 行。逐条路径计数，含重复内容。额外的循环轮次和合成文件单独验证，不计入帧数。

**Chimera 的 95 帧全部通过。** 以 Netflix 版为三方对照，Rust 分别用 1 和 4 个 dav1d 线程读取 480×270、10 位、4:2:0 的原生平面。每帧的显示时长和可见 Y、Cb、Cr 字节均与 libheif 1.23.7、libavif 1.4.2 一致。三方共用 dav1d 1.5.1，验证范围是容器、时序、解码器状态及像素交付。本轮在 Linux x86-64 验证正确性，未测性能。

[随机跳转](#随机跳转)同时验证 11 条路径的帧号定位、时间戳定位和后继帧。跨样本文件的第 2 帧在 libavif 直接定位时失败，Rust 从前一个同步点解码后与顺序结果一致。

[多段编辑与延迟出帧](#多段编辑与延迟出帧)另验 9 组剪辑的 47 个显示位置。4 线程帧并行下，11 条原始动画含额外循环共交付 329 帧，全部符合预期。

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
- 另按[上游变帧率测试](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vfr_durations.cc#L197-L216)用 libheif 和 libaom 生成 64×64 的三帧灰阶 AVIF。时基 90,000，三方的起点均为 0、100、350，时长均为 100、250、400。第二个文件声明播放 3 遍，libavif 返回额外重复 2 次。Rust 最多请求 4 遍，libheif 最多请求 10 帧，均在第 9 帧之后结束，累计 2,250 刻度。尚缺转换为 RGB 后的时长断言。

## 多轨与循环对照

[轨道清单](avif-tracks.csv)以仓库和路径区分同名文件。时长和像素按每个文件的物理帧序号从 0 核对。除 Android Chimera 外，所有文件都直接交给两套参考库。共核对 315 个颜色样本的原始字节及媒体时长，包含负例第二个样本。只有可完整交付的帧才进入像素表。

| 官方文件 | 路径数 | 首轮交付帧数 | 核对重点 |
| --- | ---: | ---: | --- |
| Chimera | 2 | 190 | 10 位 4:2:0、跨帧预测、展示已有帧 |
| alpha_video | 2 | 96 | 640×480，8 位，颜色与有限范围 Alpha 同步 |
| colors-animated-8bpc | 1 | 5 | 单轨，无辅助平面 |
| colors-animated-8bpc-audio | 1 | 5 | 电影长度 102/600 秒，画面只占 100/600 秒。音轨不延长画面 |
| colors-animated-8bpc-alpha-exif-xmp | 1 | 5 | 8 位 Alpha，连续两轮 |
| colors-animated-12bpc-keyframes-0-2-3 | 1 | 5 | 12 位 4:2:2 和 12 位 Alpha，声明的同步帧为 0、2、3，连续两轮 |
| colors-animated-8bpc-depth-exif-xmp | 1 | 5 | 深度独立于 Alpha，连续两轮 |
| poc_b_506387278 | 1 | 2 | 第二帧的帧头和图块分布在相邻的样本中 |
| animated_alpha_sample_without_shown_frame | 1 | 1 | 负例的第二个 Alpha 样本没有可显示帧 |

**Alpha 与深度。** 107 帧含 Alpha，默认保留编码范围，逐字节匹配 libheif。97 帧标记为有限范围，10 帧为全范围。按原位深扩展后，91 帧的值发生变化，全部 107 帧均与 libavif 的 Alpha 一致。5 帧深度单独与 libheif 比较。libavif 在该文件上只提供颜色帧。负例遵照[上游测试](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/tests/gtest/avifanimationtest.cc#L104-L133)，Rust 在第二帧返回 `missing alpha picture`，迭代随后结束。不会沿用上一帧的透明度或代填不透明值。

**相邻样本图块。** `samples()` 保留容器的原始范围和时间。`decoder_input(i)` 只有在前一个样本包含两组带图块的帧头、后一个样本仅含续接图块和可选填充时，才把第二组帧头和图块作为后一个输入包的前缀。仍检查解码结果的时间标记和出帧数。没有对任意分包或延迟输出放宽校验。

**时钟与循环。** 按 `tref/auxl` 和 `auxi` 关联辅助轨，要求尺寸、样本数、每帧实际时长和播放轮数一致。允许媒体时基不同，以整数交叉相乘校验。`SequencePlays::Finite(n)` 的次数包含首轮，`Infinite` 表示无限循环。3 条可完整解码的无限循环文件各验证 2 遍。Rust 与 libheif 连续解码，libavif 读取单轮，逐轮比对，并检查 Rust 和 libheif 的连续时间线。

## 使用方式

```rust
fn read_frames(bytes: &[u8]) -> Result<(), heif_avif::DecodeError> {
    let decoder = heif_avif::SequenceDecoder::with_playback(bytes, 4, 2)?;
    let timescale = decoder.timescale();
    for frame in decoder {
        let mut frame = frame?;
        println!("{} / {} at {}/{} s", frame.play_index, frame.index, frame.pts, timescale);
        // 仅在需要全范围覆盖值时调用，重复调用不会二次扩展。
        frame.expand_alpha_to_full_range()?;
    }
    Ok(())
}
```

`heif_core::AvifTrack::parse(bytes)` 选取唯一启用的 `pict` 或 `vide` 主轨。多轨文件可用 [P10.13 的按 ID 选择接口](sequence-tracks.zh-CN.md)。`alpha_track()`、`depth_track()` 返回关联的单色轨，`audio_track_ids()` 只报告共存音轨的 ID。每条视觉轨有独立的 AV1 参考帧。`SequenceFrame` 拥有 `image` 和可选的 `alpha`、`depth` 平面，调用方可保留或释放。

`new` 和 `with_threads` 默认只读一轮。`with_playback(bytes, threads, max_plays)` 允许 1 至 64 个颜色解码线程，辅助轨逐个单线程解码。调用方必须给出正数轮次上限，有限轮次不会突破文件声明。每轮重置参考帧和 `index`，`pts` 按媒体刻度连续递增，`play_index` 从 0 开始。错误只报告一次。

解析限定非分片、自包含的 `av01` 视觉轨、方形像素和恒等显示矩阵。支持版本 0/1 的电影、轨道和媒体头，无编辑或多段编辑，`stts` 时长游程、`stsc` 分块、定长或逐项 `stsz`、`stco` 或 `co64` 以及可选 `stss`。检查样本总数、累计时长、顺序、各块边界及 `mdat` 归属。最多 32 条轨道、每条视觉轨 1,000,000 个样本、1,024 个 `mdat`，单个解码包含前缀不超过 256 MiB，画面还受库的像素上限约束。

## 多段编辑与延迟出帧

`SequenceDecoder` 默认按编辑后的时间线播放一遍。`with_options` 可以限制轮次、开启颜色帧并行，或者通过 `ignore_edit_list: true` 按原始样本顺序读取一遍。两种策略都要求文件的编辑列表通过校验。辅助轨仍各用一个独立的单线程解码器。

```rust
fn play(bytes: &[u8]) -> Result<(), heif_avif::DecodeError> {
    let options = heif_avif::SequenceOptions {
        threads: 4,
        frame_delay: 4,
        max_plays: 2,
        ..Default::default()
    };
    let decoder = heif_avif::SequenceDecoder::with_options(bytes, options)?;
    let ticks = decoder.duration();
    let mut cursor = decoder.into_cursor();
    let frame = cursor.seek_frame(0)?;
    println!("显示帧 {} 来自样本 {}，每轮 {} 刻度", frame.index, frame.sample_index, ticks);
    Ok(())
}
```

| 查找目标 | 使用接口 | 时间单位 |
| --- | --- | --- |
| 文件中的原始样本 | `track.samples()`、`track.sample_at_pts(t)` | `track.duration` 是物理媒体总时长 |
| 单轮剪辑结果 | `track.frame_timing(i)`、`track.frame_at_pts(t)` | `track.presentation_duration()` 包含空白区间，按 `track.presentation_timescale()` 换算 |
| 当前播放策略 | `decoder.frame_count()`、`decoder.duration()` | 单轮帧数和总刻度，忽略编辑时对应原始媒体 |
| 跨轮定位 | `cursor.seek_frame(n)`、`cursor.seek_timestamp(t)` | 帧号和时间戳跨轮累计，两者都从零计数 |

本组 `elst` 版本 0、1 对照覆盖速率为 1 的裁剪、重排、重复选段及空白。片段长度使用电影刻度，起点使用媒体刻度。通过整数换算和区间求交得到每一帧实际显示的时长。以 90,000 刻度/秒的变帧率文件为例，物理帧时长为 100、250、400。播放 `[5, 625)` 时仍显示这三帧，时间戳变为 0、95、345，时长分别为 95、250、275。`media_time = -1` 只推进时钟，不生成画面。在空白处按时间戳跳转会返回错误并保持原有位置。颜色、Alpha、深度要求各段媒体区间及空白位置等时。

每条视觉轨至多 1,024 条编辑，单轮至多 1,000,000 个显示帧。索引仅存每段的时间和样本边界。重复次数作用于整份编辑列表，不复制样本。单条从零开始的全长编辑沿用小于一个电影刻度的舍入容差。[P10.12](sequence-timeline.zh-CN.md) 另用独立的整数播放时基精确表示分数裁剪和正向变速，支持定格和末轮截断。仍拒绝全空白、倒放和越界。

`frame_delay` 默认 1，可选 1 到 16，且不能超过颜色线程数。送包和取帧分别推进，按原始样本号检查返回画面。遇到暂时不能接收输入的情况，先取可用画面，再重试原包。分段解码时只向 dav1d 提交到当前片段覆盖的最后一个样本，取完缓存画面后再切段。显式跳转会放弃旧队列，从共同同步点重新建立各轨参考帧。每个可见样本仍须恰好对应一帧。没有画面时不会跨轮借帧。`pending_samples()` 报告已提交且尚未显示的颜色样本数，这个值包含解码器暂存的压缩包。

### 如何对照

- [延迟回放](avif-delay.csv)以 4 个颜色线程、`frame_delay = 4` 运行全部 11 条路径。314 个首轮有效帧加 15 个额外循环帧，共 329 帧与低延迟模式的时长、布局、颜色及辅助平面逐字节对齐。各路径实测最多积压 1 至 4 个样本。10 条正例每轮最后一帧后待输出数均为 0。负例仍在第二帧缺 Alpha 时停止。
- [9 组剪辑](avif-edits.csv)从 6 份官方动画和 1 份 libheif 生成的变帧率文件临时派生，保留原始媒体字节和偏移。编辑列用 `电影刻度长度@媒体起点` 表示，`samples`、`pts` 和 `durations` 记录单轮，`frames` 含重复轮次。独立脚本逐一求交，将三方核对过的物理帧映射到目标时间线。47 个显示位置在单线程低延迟和 4 线程帧并行模式各验一次，另按帧号和时间戳合计跳转 266 次并核对后继帧。9 份文件忽略编辑时都按物理顺序播放一次。
- [libheif 1.23.7](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/sequences/track.cc#L1124-L1207)对 9 份剪辑均回放原始时间线，开启或关闭 `ignore_sequence_editlist` 的结果相同。[libavif 1.4.2](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/src/read.c#L3994-L4032)对 6 份无重复标记的剪辑返回物理帧，另 3 份多段重复编辑在解析时拒绝。两者用于核对原始像素和时长。剪辑后时间线使用脚本的独立计算结果验收。
- [补充测试](../crates/heif-avif/tests/sequence.rs)在同一文件中组合颜色、Alpha 和深度轨。1、2、4 帧延迟下检查片段入口、末尾、空白和跨轮定位。单帧循环按 100 或 50 轮上限截断无限或超过 32 位的轮数，另连续排空 200 轮。无画面输入仅提交第一轮的 3 个样本，重复读取不再送包。

## 随机跳转

`SequenceDecoder::into_cursor()` 复用已有索引、播放位置及解码上下文。`SequenceCursor` 的两个跳转接口直接交付目标帧，下一次 `next()` 读取它的后继帧。即使读到末尾或遇到解码错误，也可以重新发起显式跳转。越界请求不会改变当前位置。

```rust
fn read_at(bytes: &[u8], number: u64) -> Result<(), heif_avif::DecodeError> {
    let mut cursor = heif_avif::SequenceDecoder::with_playback(bytes, 4, 2)?.into_cursor();
    let frame = cursor.seek_frame(number)?;
    let last_tick = frame.pts + u64::from(frame.duration) - 1;
    let at_end = cursor.seek_timestamp(last_tick)?;
    assert_eq!((frame.play_index, frame.index), (at_end.play_index, at_end.index));
    let start = cursor.last_seek_start();
    let next = cursor.next().transpose()?;
    println!("start={start:?}, next={:?}", next.map(|f| f.pts));
    Ok(())
}
```

- **帧号和时间单位**　帧号从 0 开始，跨轮累计。时间戳按播放刻度计，单位为 `1 / decoder.timescale()` 秒，按 `[pts, pts + duration)` 定位。帧的首刻度归该帧。空白及播放结束处没有对应帧。单轮剪辑时间用 `AvifTrack::frame_at_pts` 查找，原始媒体时间用 `AvifTrack::sample_at_pts`。多轮定位按单轮时长计算，不展开索引。
- **共同同步点**　`nearest_sync_sample` 从目标向前查找颜色、Alpha、深度都声明为同步的样本。轨道在解析时已逐帧校验实际时长。音轨不参与。12 位文件中颜色同步点为 0、2、3，Alpha 还有 4。定位索引 4 时两轨一起从 3 起播。`last_seek_start()` 记录实际采用的轮内索引。
- **起播与回退**　每次尝试都清空各轨参考帧，重送各自的 `av1C` 配置。非零起点须能独立解出关键帧。若样本承接前一包的图块或解码失败，则整组回退到更早的共同同步点。最多尝试 3 个非零起点，随后从 0 开始。资源上限错误直接返回。中间帧仍校验尺寸、格式、时间标记和输出数，跳过向调用方复制像素。若从头也失败，交付错误并停止，直到下一次显式跳转。只有首帧可独立起播的序列，跳到末帧仍需解码完整一轮。

### 逐项对照

[跳转明细](avif-seek.csv)按仓库、路径、播放轮次和帧索引记录。每种配置逆序访问 330 个位置，包括 315 个首轮目标和 3 条循环正例的 15 个第二轮目标。每次按帧号定位，再检查该帧首刻度和最后一个有效刻度。只有一个刻度的帧只查一次时间戳。1 线程低延迟、4 线程低延迟和 4 线程帧并行各执行 330 次帧号跳转和 636 次时间戳跳转，合计 2,898 次范围内的跳转。越界请求单独验证。2,892 次输出完整帧，6 次命中同一缺 Alpha 的负例，全部符合预期。每次还检查后继帧、轮次切换、末尾或错误状态。

| 首轮物理位置 | 数量 | Rust 跳转与顺序解码 | libavif 独立定位 |
| --- | ---: | --- | --- |
| 常规目标 | 313 | 时基、帧号、PTS、时长及原生平面一致 | 可见 YUV 和全范围 Alpha 一致 |
| 跨样本文件索引 1 | 1 | 声明同步点为 1，回退到 0 后逐字节一致 | `AVIF_RESULT_DECODE_COLOR_FAILED`，顺序解码成功 |
| 隐藏 Alpha 文件索引 1 | 1 | 同样返回缺少可显示 Alpha 的错误 | `AVIF_RESULT_DECODE_ALPHA_FAILED` |

每个物理样本用新的 libavif 解码器调用 `avifDecoderNthImageTiming` 和 `avifDecoderNthImage`。时间戳检查基于其整数时间区间。第二轮复用同一物理样本的 libavif 结果。Rust 的原始 Alpha 和深度与顺序解码逐字节核对，原生顺序结果已与 libheif 核对。libavif 比较全范围 Alpha，不提供该深度轨。另用原版生成的一轮和三轮变帧率文件验证定位，未计入上表。

## 回归和剩余范围

[固定清单](../benchmarks/avif-gain/official.json)的 251 条路径对应 242 份内容。[主图回归](avif-official.csv)维持 247 份像素一致、1 份仅 Rust 成功、3 份双方拒读。另有 15 条增益图候选，11 条增益平面及合成均相同，4 条双方拒读。[独立图像项](avif-selection.csv)和显式轨道均单独验收。Android 版的动画可读，默认主图入口依旧拒绝缺失的 `pitm`。

[P10.11](sequence-auxiliary.zh-CN.md) 已支持透明和派生图封面、预乘 Alpha 与深度轨。[P10.12](sequence-timeline.zh-CN.md) 支持同尺寸 av01 多描述切换。[P10.14](sequence-dynamic.zh-CN.md) 可在独立同步点切换 AV1 与 HEVC。[P10.22](sequence-audio.zh-CN.md) 支持音频包和剪辑区间，尚未提供音频解码或兼容 C ABI。[P10.8 序列编码](sequence-encode.zh-CN.md)另验 Chimera 和 alpha_video 的无损重编码。[P10.9](sequence-composition.zh-CN.md)验证两段动画独立添加静态封面。[HEIC 动画](heic-sequence.zh-CN.md)另有逐帧解码和三方对照。[复跑命令](../benchmarks/avif-gain/README.md#avif-sequence-replay)使用校验过的官方文件和源码包。仓库只保存命令、清单、合成测试代码及核验数据。
