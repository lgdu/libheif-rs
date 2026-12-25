# P10.14 · AV1 显示顺序、倒放和动态样本描述

[126 份合成文件](sequence-dynamic.csv)在 Rust 上全部符合无损源和独立时间计算，共 1,326 个显示帧、10,284 次成功定位。支持 `av01` 和 `hvc1` 在同一轨道的独立同步点来回切换。**给其他播放器交付文件时，建议保持单一编码，并将需要的显示顺序预先写成普通正放帧。** 这次对照中，libheif 1.23.7 能逐包读出混合轨，但对倒放和 AV1 重排的播放结果有差异。FFmpeg 7.1.5 会漏掉中间异编码段。

## 接口和时间语义

```rust
use heif_sequence::SequenceDecoder;

fn inspect(file: &[u8]) -> Result<(), heif_sequence::DecodeError> {
    let mut player = SequenceDecoder::with_track(file, 0, 4, 2)?;
    let hz = player.timescale();
    for frame in &mut player {
        let f = frame?;
        println!("{}x{} sample={} pts={}/{} duration={}",
                 f.image.width, f.image.height, f.sample_index, f.pts, hz, f.duration);
    }
    let first = player.seek_frame(0)?;
    let same = player.seek_timestamp(first.pts)?;
    assert_eq!(first.sample_index, same.sample_index);
    Ok(())
}
```

- `SequenceDecoder::new` 要求唯一启用的主轨，默认单线程、一轮。`with_track` 接受轨道 ID（0 选首个启用的主轨）、线程数和最多播放轮数。帧号和时间戳跨轮累计，定位返回目标并将游标留在后继帧。空白段没有图像。每帧返回该描述的原生平面、色彩信息及关联 Alpha 和深度，调用者应按帧读取尺寸。
- 只查目录、压缩包和时基可用 `heif_core::MixedTrack`。`sample_dimensions` 和 `sample_entry` 接受物理样本序号。`decoder_run` 返回当前连续描述对应的本地 `AvifTrack` 或 `HeicTrack`，借用原始压缩数据。外层应用剪辑，每条轨道独立映射显示帧。单编码用户仍可直接使用 `heif_avif` 和 `heif_heic`。
- `SequenceWriter` 以解码顺序接收压缩包。`push_sample_at`、`push_alpha_at` 和 `push_depth_at` 独立指定显示位置。AV1 测例在每个三帧组内按 `0,2,1` 显示，解码仍按 `0,1,2` 输入。这是容器的 `ctts` 映射，不涉及改变 AV1 码流的预测结构。`ctts` v1 用有符号偏移，v0 将偏移整体增加 20 刻度并用 `elst` 补偿。原始 `dts`、`decode_duration`、`composition_time` 和剪辑后的播放时间分别核对。
- `SequenceEdit::reverse(180, 270, 98_304)?` 表示以 1.5 倍速从媒体刻度 270 向前倒放，持续 180 个电影刻度。两种时钟在此例均为 1,000 Hz。起点是区间右端，恰落在帧边界时先取左侧帧。`speed` 是正的 16.16 定点幅值，`rate` 保留原始 32 位，`signed_rate()` 返回带符号值。分段剪辑按帧区间求交，允许部分首尾帧、正反切换、空白和不完整末轮。
- `SequenceConfig::with_dimensions` 为各个描述指定编码尺寸，`SequenceDescriptions` 以从 1 开始的编号标记每个物理样本。`finish_with_descriptions` 写入配置表和切换点，混合编码电影用 `msf1`。`SequenceConfig` 新增 `AvifSized` 和 `HeicSized`，下游穷举匹配需处理这两种变体。[写入示例](../benchmarks/sequence/dynamic.rs)拼接独立编码的闭合 GOP。单个 `SequenceEncoder` 实例的输入布局保持固定。

## 三方对照

用 12 组无损 4:2:0 源分别生成 8、10、12 位 HEVC 和 AV1，尺寸为 64×64 或 96×64。每组 9 帧，每三帧一个独立同步点，时长按 40、20、30 ms 重复。源文件用 libheif 逐字节、FFmpeg 逐帧 SHA-256 先行验证。Rust 按 A → B → A 的顺序无转码封装，切换位置为从零开始的 3、6。27 份保持单描述，27 份仅改变宽度，36 份仅改变编码，36 份同时变化。54 份含 AV1 重排，66 份含负速率，类别有交集。

下表按**整份文件**计数。Rust 比较物理序号、原生尺寸、位深、逐字节像素、PTS 和时长。Python 用有理数独立求出期望播放区间。原版逐帧 API 只对照尺寸、位深、像素和时长，未给出逐帧 PTS。FFmpeg 比较 `showinfo` 在输出缩放前的帧尺寸、格式、校验和、PTS 和时长。数字表示本组满足各自全部条件的文件数。

| 播放方式 | 文件 | 每份显示帧 | Rust | libheif 1.23.7 | FFmpeg 7.1.5 |
|---|---:|---:|---:|---:|---:|
| 正放，无重排 | 24 | 9 | 24 | 24 | 12 |
| 整段倒放 | 24 | 9 | 24 | 0 | 0 |
| 正反分段及部分末轮 | 24 | 17 | 24 | 0 | 0 |
| AV1 重排 v0 | 18 | 9 | 18 | 0 | 0 |
| AV1 重排 v1 | 18 | 9 | 18 | 0 | 0 |
| 重排及 1.5 倍倒放 | 18 | 9 | 18 | 0 | 0 |
| 合计 | 126 | — | 126 | 24 | 12 |

1. 分段组从 260 ms 以二倍速倒放 80 ms，空白 10 ms，从 20 ms 正放 95 ms，再从 150 ms 半速倒放 130 ms。下一轮只播 55 ms。Rust 在 1、4 线程各验顺序播放，按帧号、帧首和帧末刻度定位，并检查后继帧，共 7,956 次成功定位。54 份同编码文件另用专用解码器按帧号和帧末定位 2,328 次。拒绝越界、落入空白的请求。
2. libheif 的 `heif_track_get_next_raw_sequence_sample` 读出 1,134/1,134 个压缩包，字节和解码时长全部相同。启用剪辑后 `heif_track_decode_next_image` 对每份均输出 9 帧。24 份普通正放含 12 份跨编码，全部一致。另有 36 份正向 AV1 重排仅时长一致，像素顺序不同。
3. ffprobe 忽略剪辑后，同编码每份返回 9 包。72 份混合编码均只返回序号 0、1、2、6、7、8，FFmpeg 日志记录 `multiple fourcc not supported`。返回的 918 包逐个核对长度和 SHA-256。表中另列原始包的 DTS 差、PTS 和时长。启用剪辑后，42 份整段负速率文件没有可比帧（退出失败或无帧输出），用 `unavailable` 单列。
4. [独立单测](../crates/native/sequence_encode_tests.rs)还覆盖 AV1 颜色、Alpha 和深度各自重排，以及 HEVC B 帧倒放。[混合轨单测](../crates/heif-sequence/tests/switch.rs)验证预乘三轨、位深和尺寸一起变化。这些单测不计入 126 份对照。

## 公开回归与限制

[106 份 HEIC](heic-public.zh-CN.md)和 [251 条 AVIF 路径](avif-sequence.zh-CN.md)的 12 张结果表与 P10.13 逐字节相同。HEIC 的 101 份静图、202 项输出一致，另有 5 份控制输入。AVIF 主图 247 条一致，1 条仅 Rust 可读，3 条双方拒读。

另外把[公开动画](sequence-dynamic-public.csv)直接交给新播放器，与专用解码器核对 8 条 HEIC 的 550 帧和 11 条 AVIF 的 314 帧，含 108 次首、中、尾定位。核对原生平面、颜色信息、Alpha、深度、预乘标记、时间和终止行为。缺少可显示 Alpha 的负例在首帧后仍返回错误。公开路径含两个仓库收录的相同动画，未将它们算作独立制作的多描述样本。

当前处理自包含、非分片的视觉轨。尺寸须在轨道画布内，描述切换须从独立同步样本开始，重排不能越过切换边界。配对的辅助轨须在每个显示位置对齐。倒放或 AV1 非顺序输出可能从同步点重新解码，避免缓存整段图像，长 GOP 的延迟仍需测量。[P10.23](sequence-remux.zh-CN.md) 支持 HEVC 中间非输出样本和同编码格式变尺寸重封装。混合编码轨的解码前导、非连续前导图像仍有限制。真实多描述文件和更多播放器仍待验证。详见[计划](roadmap.zh-CN.md)和[兼容性矩阵](compatibility.zh-CN.md)。

## 复跑

Linux x86-64，libheif 1.23.7、libde265 1.1.3、dav1d 1.5.1、x265 4.1、libaom 3.12.1、FFmpeg 7.1.5。仅将 Rust 端 HEVC 解码器换成 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，126 行对照结果逐字节相同。其他 FFmpeg 版本的诊断和处理方式可能不同。公开样本目录分别以仓库名和样本来源名为第一级子目录。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/dynamic.py --check
python3 benchmarks/sequence/dynamic_public.py --avif-data "$AVIF_DATA" --heic-data "$HEIC_DATA" --check
cargo test --locked --workspace --all-features --test sequence_writer
cargo test --locked -p heif-sequence
```
