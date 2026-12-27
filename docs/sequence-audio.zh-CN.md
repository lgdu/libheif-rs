# P10.22　HEIC 和 AVIF 的音频剪辑、编码延迟与变帧率

> [P14.1 通用音轨](p141.zh-CN.md)　除复制已有音轨外，还可直接写入自包含音频描述和数据包。支持纯音频、联合封装与分片，已与 FFmpeg 核对 PCM、AAC、Opus。

[音频与播放器对照](sequence-audio.csv) · [变帧率预览](sequence-vfr.csv) · [原版 RGB 时长用例](sequence-vfr-rgb.csv) · [多轨联合导出](sequence-joint.zh-CN.md)

**剪辑按播放时间生效，原始音频包全部保留。** 编辑列表可跳过编码器延迟、设置空白段和选择多个区间，但不删除选区外的内容。需要永久移除被剪掉的录音时，不能使用这种导出方式。

## 选择时间轴

| 接口 | 时间与行为 |
|---|---|
| `movie.audio_edits(id)` | 读取原始 `elst` v0/v1。段长用电影时钟，起点用该音轨的媒体时钟。没有编辑列表时返回空数组 |
| `mux.copy_audio_track(&movie, id)` | 复制一次完整音轨，保留正常速率的编辑、声明的延迟、压缩包、恢复分组和多描述切换。视轨循环不重复音频 |
| `mux.copy_audio_clip(&movie, id, start, duration)` | 对**已有播放时间**取半开区间。起点和长度都用目标电影时钟。继承原有预跳，可跨剪辑段与空白段 |
| `mux.copy_audio_track_with_edits(&movie, id, &edits)` | 用绝对媒体偏移替换编辑列表。编码器已提供延迟但文件尚未标注时可用。段长用目标电影时钟 |
| `movie.audio_windows(id)` | 按播放顺序返回每个可听区间的物理包下标、从 1 开始的描述编号、PTS、包内偏移和有效长度。后三项均为音轨媒体刻度，空白用 PTS 跳变表示 |

下例在已有视觉组的 48 kHz 电影中，从剪辑后的第 2,048 个采样点开始播放 8,016 个采样点。若源文件已通过 `elst` 跳过 1,024 个采样点，最终媒体起点是 3,072。

```rust
use heif_core::SequenceMovie;

let source = SequenceMovie::parse(&input)?;
let audio_id = source.tracks().iter().find(|t| t.handler == *b"soun").unwrap().id;
let new_id = mux.copy_audio_clip(&source, audio_id, 2048, 8016)?;
let bytes = mux.finish()?;
let output = SequenceMovie::parse(&bytes)?;
for window in output.audio_windows(new_id)? {
    // 对原始解码结果，取本包 [offset, offset + duration) 的采样帧。
    // 以 window.pts 调度。不要把已由播放器扣过的延迟再扣一次。
}
```

- 使用 `SequenceMuxer::new` 时需要先写视觉组。重封装已有动画时，`export_for_player` 遇到带剪辑的音轨需要 `allow_edits: true`。默认拒绝，防止忽略编辑的播放器暴露隐藏内容。`PlayerExport.edits` 和 `preroll` 仍只计视觉组。
- [音轨实现](../crates/heif-core/src/sequence/write/audio.rs)保留本地 `soun/mp4a` v0 的所有 `esds` 与 `stsc` 描述索引。切换要求同步样本，重建每个包的文件偏移。支持带完整映射的固定长度 `roll` 或 `prol` 恢复组。恢复距离与应跳过的采样点数含义不同。不会把恢复距离当成编码延迟猜测。
- [音频区间](../crates/heif-core/src/sequence/movie.rs)适用于返回未裁切 PCM 的解码器。先解码必要的前导包，再按区间取样。当媒体频率等于采样率时，一个刻度对应每声道一个采样点。对已自动预跳的输出不应再裁一次。
- 复制时不对音频重采样。播放器导出选取能表示各编辑边界的共同时钟。手动封装时若刻度无法整除，返回错误。P10.22 的样本限于非分片、本地、无引用的启用音轨。暂不支持重复音频编辑、倒放、变速、纯空白、加密或外部引用。没有实现 AAC 编解码器。
- 44.1 kHz 对照中，尾部可听长度为 9,854 个采样点，原始电影的 `elst` 为 223 ms，`tkhd` 为 224 ms。仅在单段正常速率、两个值分别符合媒体末尾的最近取整和向上取整、并存在冲突或越界时，使用精确媒体末尾。保留原始编辑查询值，不扩展明确的短剪辑。

## 样本与判定

Linux x86-64，libheif 1.23.7、FFmpeg 7.1.5、GStreamer 1.26.2。使用固定种子的合成噪声，由 FFmpeg 编码 AAC。每个场景配 8 帧无损灰阶画面与独立 Alpha，写成 HEIC、AVIF 各 `pict` 和 `vide` 两种。共 11 种场景、44 份输出、352 个可见帧。以下是每份文件的音频数据，单位为每声道采样点。

| 场景 | 媒体起点 | 预期可听 | FFmpeg 默认 | GStreamer 默认 |
|---|---:|---:|---:|---:|
| `primed` 原有预跳 | 1,024 | 12,288 | 12,288 | 11,264 |
| `tail` 非整包结尾 | 1,024 | 12,000 | 12,288 | 11,264 |
| `clip` 按包边界起播 | 3,072 | 8,016 | 8,192 | 7,168 |
| `inside` 包内起播 | 1,357 | 8,016 | 8,883 | 7,859 |
| `delay` 绝对媒体偏移 | 1,024 | 8,016 | 8,192 | 7,168 |
| `gap` 开头另有 960 个空白刻度 | 1,024 | 7,056 | 7,168 | 6,144 |
| `splice` 两段拼接 | 1,024 和 8,192 | 8,016 | 8,192 | 6,144 |
| `fraction` 分数帧率 | 1,024 | 12,288 | 12,288 | 11,264 |
| `multi` 同声道多描述 | 1,024 | 12,288 | 12,288 | 11,264 |
| `channels` 单声道、双声道、单声道 | 1,024 | 12,288 | 12,288 | 9,216 |
| `rounded` 44.1 kHz 取整 | 1,024 | 9,854 | 10,240 | 9,217 |

除 `rounded` 外均为 48 kHz。空白段没有插入实际的静音包。`gst_samples` 按缓冲区字节数和实际声道数计算，`gst_start` 与 `gst_end` 另从运行时间换算，允许观察时间戳与交付量不一致的情况。多描述用两份独立编码的 AAC 生成三个块，包数为 4、5、4，描述编号为 1、2、1。它验证描述切换与包保留，未评估音频拼接处的听感。

## 对照结果

- **压缩内容和有效区间**。44 份共 564 个音频包。逐个比对原始包、描述编号、解码时间、时长、完整 `stsd` 和恢复分组。FFprobe 关闭编辑后另核对重封装前后的音视频包摘要与时间。对源录音和输出分别让 FFmpeg 跳过编辑，解出完整的单声道 s16le PCM。用预设区间独立切源录音，与按 Rust 返回的包内区间拼出的 PCM 比较，44/44 对齐。声道切换对照统一下混到单声道，未断言每个声道分别相同。
- **默认音频播放**。FFmpeg 对 16 份文件返回预期 PCM。另 28 份的预期区间一致，尾部多出 112 至 867 个采样点。GStreamer `playbin` 在这组输出中交付的 PCM 均短于目标。比较导出前的 HEIF 和导出后的 HEIF，两种播放器各自的输出均未改变，GStreamer 另对照实际缓冲区摘要、声道数和时间戳。`gst_pcm=same` 表示重封装前后相同，不表示达到预期长度。原版 libheif 没有列举出 `soun`，不参与音频解码判定。
- **画面与时间**。1、4 线程的 Rust 原生平面、帧序和时间均一致。原版 libheif 的 44 份颜色及帧时长一致。22 份 `pict` 交付了 Alpha，22 份 `vide` 未交付。FFmpeg 按轨读出的颜色、Alpha、PTS 和时长全部一致。GStreamer 对所有 22 份 `vide` 交付正确像素和 PTS，20 份变帧率文件的缓冲区时长不同，标为 `duration`。22 份 `pict` 只交付音频。
- **变帧率和分数帧率**。10 个场景的时长为 20、28、12、17、23、20、20、27 ms，合计 167 ms。`fraction` 使用每帧 1001/30000 秒，48 kHz 音轨与 30 kHz 画面在 240 kHz 的电影时钟上无舍入。此前 [P10.21](sequence-joint.zh-CN.md) 的 HEVC B 帧差异仍独立记录，本批画面全帧内编码。
- **上游用例**。`tests/sequence_vfr_durations.cc#L197` 选用 AV1 分支。原版编码的 3 帧在原生与交错 RGB 路径均返回 100、250、400 刻度。Rust 在 1、4 线程下对照原生与 RGBA8 提取的 RGB，核对时长、PTS、帧数和布局。该断言没有比较不同颜色转换器的 RGB 字节。

## 变帧率预览

[alpha_playback](../crates/heif-sequence/examples/alpha_playback.rs) 支持固定尺寸、连续的 SDR 时间轴。按每段帧率构建显示时间表达式，单独设置 MOV 末包长度和 APNG 末帧延迟。最多 2,048 个连续时长段、96 KiB 过滤器表达式。APNG 的时长分数需能约成两个 16 位整数。仍需显式传入 `--visual-only` 才可省略音频或深度。

6 组预览共 48 帧。FFmpeg 读回全部 MOV 的 RGBA 与时间一致。GStreamer 的 MOV 像素和 PTS 均一致，其中 4 组逐帧时长不同。APNG 的 `fcTL` 分数全部正确，FFmpeg 读回 2 组分数帧率文件时将 1001/30000 秒取整为 0.033370 秒，逐帧累计产生偏差。原始时长与播放器输出分列。

## 复跑

准备 [P10.21 依赖](sequence-joint.zh-CN.md)和 [AVIF 官方对照工具](avif-sequence.zh-CN.md)，另需 FFmpeg 的 AAC 编码器、`anoisesrc`、`setpts` 和 `setts`。脚本只生成临时媒体。非上述版本的播放器可去掉 `--check` 查看本机差异。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo build --release --locked -p heif-sequence --example alpha_playback
cargo test --locked -p heif-core --test sequence_writer -- export::
python3 benchmarks/sequence/audio.py --check
# --encoder 可指定按 AVIF 官方对照流程编译的 official-original 路径
python3 benchmarks/sequence/vfr_rgb.py --check
```

[媒体生成和读取](../benchmarks/sequence/audio.rs) · [独立区间、PCM 和播放器比较](../benchmarks/sequence/audio.py) · [RGB 与原生时长](../benchmarks/sequence/vfr_rgb.py)
