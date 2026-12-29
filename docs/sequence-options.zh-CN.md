# P10.26　序列配置与上游测试

对照 [libheif 1.23.7](https://github.com/strukturag/libheif/tree/v1.23.7)。两种格式均可通过 Rust 的 `SequenceProfile` 设置上游的 8 个序列编码字段。[30 组配置复制](sequence-option-copy.csv)全部相同。[156 份常规文件](sequence-profiles.csv)各由 Rust 和 libheif 读取，两端对同一文件的 1,092 帧给出相同的时长、NCLX 和原生平面。**跨写入端仍有差异**，集中在色彩转换和 HEIC 不受限 GOP。[另测 6 份变帧率重排文件](sequence-reordered-vfr.csv)，其中 3 份原版输出存在时长错配。

## 选择入口

`heif_avif` 和 `heif_heic` 提供相同入口。编码需开启 `encode` 特性。以下示例接收一帧已验证的原生 YUV 数据，写一条视频轨并按原始时间读取。

```rust
use heif_avif::{
    PlanarImage, SequenceDecoder, SequenceDecodingOptions, SequenceEncoder,
    SequenceEncodingOptions, SequenceLimits, SequenceProfile, VisualHandler,
};

fn round_trip(frame: &PlanarImage) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let profile = SequenceProfile {
        keyframe_distance_min: 2,
        keyframe_distance_max: 4,
        ..Default::default()
    };
    let mut writer = SequenceEncoder::with_profile(
        SequenceEncodingOptions::libheif_defaults(),
        VisualHandler::Video,
        Some(&profile),
    )?;
    writer.push_frame(frame, None, 3000)?;
    let bytes = writer.finish()?;
    let options = SequenceDecodingOptions {
        ignore_sequence_editlist: true,
        num_codec_threads: 1,
        limits: SequenceLimits {
            max_sequence_frames: 1000,
            max_index_bytes: 16 << 20,
        },
        ..Default::default()
    };
    let mut frames = SequenceDecoder::with_libheif_options(&bytes, options)?;
    assert_eq!(frames.next().unwrap()?.duration, 3000);
    assert!(frames.next().is_none());
    drop(frames);
    Ok(bytes)
}
```

`SequenceEncodingOptions::libheif_defaults()` 选择 90,000 刻度。`with_profile` 从版本化配置取关键帧间隔，传 `None` 使用当前默认配置。原有 `SequenceEncoder::new(Default::default())` 仍使用 1,000 刻度和间隔 30。需要指定输出采样时，在提交第一帧前调用 `set_output_format`。同一编码器的输出布局固定。多描述可用 `SequenceWriter` 组合。

## 逐字段结果

[原版声明](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_sequences.h) · [初始化和复制](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_sequences.cc#L455-L507) · [Rust 值类型](../crates/heif-pixels/src/sequence.rs) · [编码入口](../crates/native/sequence_encode.rs)

| 字段 | 上游默认值 | Rust 行为及验证范围 |
|---|---|---|
| `version` | 3 | `copy_from` 按双方较低版本复制，目标版本和未覆盖的尾部字段不变。空源、共同版本 0 或未知共同版本不写入。测试目标 0–4 与源为空或 0–4。 |
| `output_nclx_profile` | 空 | v1 起沿用输入，显式配置按值保存。支持同位深、同原色与传递函数的范围和 GBR、BT.601、BT.709、BT.2020 非恒亮度矩阵转换。拒绝隐式更换原色或传递函数。 |
| `color_conversion_options` | v1、平均下采样、双线性上采样、非严格 | 也可选最近邻。4:4:4 → 4:2:0 可显式选择 SharpYUV，默认用 sharpyuv-rs。禁用或目标不适用时，需降采样的严格请求报错，非严格请求回退平均。 |
| `gop_structure` | 低延迟 | v2 起支持全帧内、低延迟和不受限。x265 不受限时启用 1 个 B 帧，间隔不足 3 时退为无 B 帧。AOM 按上游零延迟配置。更复杂的 HEVC 结构仍用 `with_gop`。 |
| `keyframe_distance_min` | 0 | v2 起非零值传入插件。测试 2–4 和固定 3。全帧内优先。未穷举场景切换。 |
| `keyframe_distance_max` | 0 | v2 起 0 沿用原版插件配置。HEIC 10/12 位默认全帧内。1 请求独立帧。非零最大值不得小于最小值，两项均限 1,000,000。同步点取真实编码输出。 |
| `save_alpha_channel` | 开 | v1 忽略关闭请求，v2、v3 可关闭。显式打开和空配置写出的 Alpha 文件相同。预乘图不能丢弃 Alpha。深度轨独立。 |
| `content_kind` | 自动 | v3 按 `pict` / `vide` 解析为图像序列或视频，可显式覆盖。传递给各轨插件，轨道类型不随覆盖而变。未验证 libaom 3.14 及以上的有损 IQ 调优。 |

以上对应 Rust 接口。矩阵保留单独的 C ABI 行，原版分配、复制和释放函数仍待 P12。

### 互读和写入差异

采用 64×64、7 帧、8/10/12 位无损输入，HEIC 与 AVIF 各 13 种配置，每组分别由两个写入端生成。原版用 x265 / AOM 编码、libde265 / dav1d 解码。单线程按未编辑的原生平面核对轨道类型、90,000 时基、Alpha、有序时长、NCLX 和像素。普通用例时长为 `100 250 400 100 250 400 100`，不受限 GOP 的常规对照用等时长 100，重排变帧率另列。这里按文件计数，每个文件由两端各读一次。

| 写入比较 | 配对数 | 结果 |
|---|---:|---|
| 默认、版本、Alpha、轨道类型、GOP、平均降采样等 11 种模式 | 66 | 两端写入后解出的像素相同。全帧内每帧同步，低延迟 2–4 的同步点均为 0、4。8 位 HEIC 不受限 GOP 为 Rust 0、4，原版 0、3。 |
| 全范围转有限范围 | 6 | 两端均标记 `1 13 6 0`。8/10/12 位最大码值差分别为 85、270、1,242。 |
| 最近邻降采样 | 6 | Rust 与独立计算的左上采样值相同。与原版写入结果最大差分别为 147、631、3,087。 |

`max_source_delta` 比较对应的测试输入或显式采样期望，`max_writer_delta` 比较两个写入端的解码值。差值单位为原生码值。测试包含极端色度，不能把这些差值换算成实拍照片的画质损失。原版 [YCbCr 直接降采样](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/chroma_sampling.cc#L40-L45)只提供平均路径。Rust 直接在平面上处理范围和最近邻，尚需逐步核对原版中间颜色转换、裁切与取整。

### 高位深默认同步点

原版 [x265 插件](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/plugins/encoder_x265.cc#L795-L804)对 10/12 位使用 `main10-intra` / `main12-intra`，随后才应用非零关键帧距离。直接沿用 x265 库的通用默认值会导致 20 对文件的同步点不同。`with_profile` 在最大间隔为 0 时对这些位深逐帧请求 IDR，避免在 `hvc1` 样本中重复参数集。显式间隔和旧的 `new` 路径保持原行为。校正后 78 对文件中 77 对的同步点相同，剩余一对均在指定间隔范围内。

### HEIC 变帧率加 B 帧

[独立记录](sequence-reordered-vfr.csv)固定 `unrestricted`、最小间隔 2、最大间隔 4。Rust 写出的 3 个位深全部由两端读回原始像素及每帧时长。原版写出的 3 份文件由原版自己读取时，像素顺序正确，帧时长发生置换。8 位输出为 `100 400 250 250 100 100 400`，10/12 位为 `100 400 250 100 250 400 100`。仅核对总时长无法发现问题。

原版 [track_visual.cc](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/sequences/track_visual.cc#L864-L878)以帧号乘当前单帧时长推导合成与解码偏移，变帧率时不等于累积时长。Rust 发现声明的显示顺序与解码器出帧顺序冲突就返回 `HEVC output sample order`。脚本要求上述差异可复现，上游修正后应重新审核这 3 项。需要与该版本原版写入端互操作时，可使用低延迟 GOP。

## 解码配置和资源限制

- `SequenceDecodingOptions` 默认选首条启用的主视觉轨，允许显式轨道 ID。默认应用编辑并最多播放一轮。忽略编辑时只读一次，仍先校验文件结构。HEIC 保留合成顺序并同步处理辅助轨。AVIF 沿用物理样本读取入口。
- `num_codec_threads=0` 对 dav1d 使用自动选择，HEIC 使用 1 个线程。显式值允许 1–64。辅助解码器独立。每个解码器累计提交 32 包没有输出时停止继续送包，每个输出最多抵销 2 包，计数下限为 0。原有帧延迟和缓存边界仍生效。
- `SequenceMovie::parse_with_limits` 在展开索引前检查 `stsz` 和 `sdtp`。`max_sequence_frames` 默认 18,000,000，0 取消调用方限制，内置每轨一百万物理样本上限仍生效。`max_index_bytes` 累计样本记录和块区间大小，`samples_with_limit` 单独限制每个载荷。两者只约束对应范围，不能作为进程峰值或完整 `max_total_memory` 保证。
- `parse_optional` 可区分无序列和无效结构。`metadata_only` 独立写入纯元数据电影。重复 `cdsc` 原样保留，反查同一来源只列一次。`stsc` 起点相同取最后一项，递减报错。用于视觉块的非视觉描述会被拒绝。

## 上游用例和公开回归

[原版执行记录](sequence-upstream.csv)按 Catch2 根用例统计，覆盖 20 个程序。选择全部 `sequence_*`、`uncompressed_sequence_*` 以及 `sdtp`、重复轨道引用、零长度电影盒、HEVC 品牌和逐帧颜色元数据。原版 43 项通过，FFmpeg 插件和 VVC 共 2 项跳过。测试构建另启用未压缩编解码器并开放内部 C++ 符号。原版通过只说明本次构建执行了该根用例，不代表所有插件或子分支均可用。

[Rust 移植状态](compatibility/test-cases.csv)按相同的上游位置逐项登记。P10.26 当时有 19 项完整移植，20 项部分移植，6 项未移植。部分项包括模拟插件、C 错误子码、颜色元数据告警、提前拒绝缺失 URI 和累计资源预算。P11 前置覆盖 JPEG 两项、VVC 一项和未压缩轨两项。另一个未移植项为 FFmpeg 插件的延迟排空和重建。

[P11 扩展构建](p11-plan.zh-CN.md)已复测这 6 项，包括 [VVC 的 32 线程延迟与末帧](vvc-latency.csv)。截至 P11.6，同一批 45 个根用例中 26 项完整移植，19 项部分移植。原始构建的跳过记录保留在原表。

| 公开样本 | 回归结果 |
|---|---|
| [106 份 HEIC](heic-public.csv) | 101 份有效 HEIC 的 202 项输出相同。5 份格式或损坏对照保留原结果。[24 帧动画](heic-sequence.csv)和[550 个跳转位置](heic-seek.csv)复验。 |
| [251 份 AVIF](avif-official.csv) | 主图 247 份相同，1 份仅 Rust 可读，3 份双方拒读。[11 条动画路径](avif-sequence.csv)共 314 帧，含负例有效首帧，另有 [330 个跳转位置](avif-seek.csv)。 |

与 [P10.25 基线](https://github.com/lgdu/libheif-rs/commit/cf6345380553c31a9cb1b0fa9957b4b1eddd8f25)核对 12 张结果表共 1,910 行及额外 8 项透明图验证，均无变化。样本文件留在本地。

## 复跑

需要项目的原生编解码器开发库、CMake、C++17、Catch2 测试依赖及 Python 3。原版测试和正式对照库使用不同的构建目录。外部插件、版本及编码决策会影响逐行对照，复跑环境使用 libaom 3.12.1、x265 4.1、dav1d 1.5.1 和 libde265 1.1.3。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/profiles.py --check
bash benchmarks/sequence/upstream.sh
python3 benchmarks/sequence/upstream.py --check
cargo test --workspace --all-features --locked
python3 tools/compatibility/matrix.py --check --library target/libheif-bench/install/lib/libheif.so
python3 -m unittest discover -s tools/compatibility
```

公开样本复跑见 [HEIC](heic-public.zh-CN.md) 与 [AVIF](alpha-depth.zh-CN.md)。
