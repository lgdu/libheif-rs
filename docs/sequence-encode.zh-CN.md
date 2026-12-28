# P10.8　HEIC 和 AVIF 动画编码与封装

> [P14.1 分片封装](p141.zh-CN.md)　支持按电影时钟分窗写出。给原版 libheif 1.23.7 使用时保留普通文件，或将支持的分片视觉组通过 `export_for_player` 导出。

Rust 写入的 HEIC、AVIF 动画均可由 libheif 1.23.7 逐帧读回，原版写入的两种格式也可由 Rust 读取。验证分为[合成文件双向互读](sequence-encode.csv)和[公开动画无损重编码](sequence-reencode.csv)。两组都比较显示时间和原生平面。没有把两种编码器生成的文件字节相等作为要求。

## 双向互读

| 格式 | 写入 → 交叉读取 | 文件 | 单轮显示帧 | 其中无损帧 | 同文件时间与像素 |
|---|---|---:|---:|---:|---|
| HEIC | Rust → libheif | 24 | 216 | 162 | 全部一致 |
| HEIC | libheif → Rust | 24 | 216 | 162 | 全部一致 |
| AVIF | Rust → libheif | 24 | 216 | 162 | 全部一致 |
| AVIF | libheif → Rust | 24 | 216 | 162 | 全部一致 |

每个文件同时用 Rust 和原版解码，分别设置 1、4 个解码线程。共 96 份文件、864 个单轮显示帧。原版通过公开的 `heif_track_decode_next_image` 读取，Rust 使用 `SequenceDecoder`。两端均选择 libde265 和 dav1d，验证侧重封装、取样、时序和辅助轨关联。无损文件的 648 帧还逐字节对照送入编码器的样本。有损文件的 216 帧只要求读取同一个文件时两端输出一致。

- 每帧 64×64、4:2:0，输入为 8、10 或 12 位。各测不透明和同位深、逐帧变化的单色 Alpha。时基为每秒 1,000 刻度，帧时长依次为 40、40、17、83、31、31、31、20、41，单轮共 334 刻度。
- 每种组合测四种设置。无损全帧内播放一次，无损低延迟间隔 3 播放两次，无损低延迟间隔 4 无限循环，有损质量 75 间隔 3 播放一次。`plays` 计入首次播放。单轮核对压缩样本索引对应的逐帧输出，另对有循环的文件实际播放两轮，限制无限循环的读取次数。
- `sync_zero_based` 为主轨的零基同步样本号。每个文件在 1、4 线程下逆序遍历目标，分别按帧号和帧区间的最后一个刻度跳转，共 3,456 次。每次都与顺序解码的帧号、PTS、时长和像素比较。
- 测试环境为 Linux x86-64，编码使用 x265 4.1、libaom 3.12.1，解码使用 libde265 1.1.3、dav1d 1.5.1。这里的线程数是解码设置。未设编码耗时和内存门槛。

## 公开动画无损重编码

从两套公开回归清单中选取三段完整动画。Rust 逐帧解码，按原媒体时基、原生位深和透明度送入同格式的无损编码器，关键帧间隔 12。用两个读取端分别在 1、4 线程下解码，每帧对照既有 [HEIC](heic-sequence.csv) 和 [AVIF](avif-sequence.csv) 记录中的时间与 YUV、Alpha 摘要。另做 668 次 Rust 跳转。仅重编码图像序列，独立封面和其他元数据不在该项验证范围内。

| 输入 | 尺寸 | 位深 | 帧数 | 单轮时长（刻度 / 每秒刻度） | 结果 |
|---|---|---:|---:|---:|---|
| `image-sequence.heics` | 640×480 | 8 | 24 | 24576 / 12288 | 时间、YUV 一致 |
| `Chimera-AV1-10bit-480x270.avif` | 480×270 | 10 | 95 | 95095 / 24000 | 时间、YUV 一致 |
| `alpha_video.avif` | 640×480 | 8 | 48 | 48000 / 25000 | 时间、YUV、Alpha 一致 |

[106 份公开 HEIC](heic-public.zh-CN.md)和 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)按已有主图、动画和负例规则另做回归。12 份回归 CSV 与 P10.7 逐字节一致。清单中的静图、非目标格式和损坏文件不计入动画编码样本数。

| 清单 | 主图与对照项 | 动画单独验证 |
|---|---|---|
| [HEIC](heic-public.csv) | 101 份静图共 202 项输出一致。另有 1 份序列封面一致、1 份 AVIF 仅原版读出、3 份两端拒绝 | 24 帧逐帧对照。另跑 [550 个跳转位置](heic-seek.csv)和 [118 个重排位置](heic-reorder.csv)，含扩展用例 |
| [AVIF](avif-official.csv) | 247 条一致、1 条仅 Rust 读出、3 条双方拒绝主图 | 11 条动画路径共 314 帧，含一条损坏动画的首个有效帧。另验 [330 个跳转目标](avif-seek.csv) |

## 接口与边界

以下默认值适用于 `SequenceEncoder::new`。需要 libheif v1–v3 的默认值、复制、轨道类型或色度配置时，使用 [P10.26 的 with_profile](sequence-options.zh-CN.md)。

两个格式的 crate 启用 `encode` 后均提供 `SequenceEncoder`、`SequenceEncodingOptions` 和 `SequencePlays`。[动画编码示例](guide/animation.md#encode-a-heic-or-avif-animation)展示逐帧写入。每条轨道复用独立的原生编码器，容器由 Rust 写入。

1. `new` 校验时基、总播放次数、关键帧间隔、线程和质量。默认每秒 1,000 刻度、一次播放、间隔 30、主画面质量 80、Alpha 无损，每个编码器 1 线程。
2. `push_frame` 接收紧密排列的 `PlanarImage`、可选的非预乘单色 Alpha 和正整数时长。支持 I400、I420、I422、I444 各 8、10、12 位，高位深为小端 16 位字。HEVC 每边至少 16 像素且色度组须完整。首帧决定布局，Alpha 可有独立位深。送帧前验证两轨，错误布局可以纠正后重试。原生编码失败后需要重新创建编码器。
3. `finish` 排空两轨，核对返回的帧号和总数。`heif_core::SequenceWriter` 也可直接接收已编码、按显示顺序排列的完整访问单元及同步标记。`push_sample` 写主画面，`push_alpha` 写对应透明度，`finish` 接收 `av1C` 或 `hvcC` 记录。直接写入时由调用者保证码流和同步标记有效。
4. 单条 `pict` 搭配可选的 `auxv`，以 `tref/auxl` 指向主轨。时长按 `stts` 表达，循环使用 `elst`，长时长使用版本 1 的时间字段。`stss` 来自实际编码结果。每条轨道最多 1,000,000 个样本，单个样本最多 256 MiB，内存文件使用 32 位偏移。

本批验证非分片序列，每轨单个样本描述，画面与 Alpha 共享时基。[P10.9](sequence-composition.zh-CN.md)另支持 HEIC 的 B 帧和两种格式的独立静态封面。[P10.11](sequence-auxiliary.zh-CN.md) 已支持透明和派生图封面、预乘 Alpha 与深度轨。[P10.12](sequence-timeline.zh-CN.md) 增加变速编辑和多描述封装。[P10.13](sequence-tracks.zh-CN.md) 可组合多条视觉轨和独立 URI 元数据轨。[P10.14](sequence-dynamic.zh-CN.md) 增加 AV1 独立重排、倒放及跨尺寸和跨编码的描述切换。[P10.17](annotations.zh-CN.md) 支持逐样本交错附加信息。音频编解码和兼容 C ABI 单独跟踪。

## 互读中发现的差异

- x265 在 `keyint=1` 时可能在样本中重复发送参数集。写 `hvc1` 时保留普通序列配置，在全帧内模式逐帧请求 IDR，VPS、SPS、PPS 只放在 `hvcC`。读取端仍校验样本 NAL 类型。
- 关闭 VUI 计时会触发 x265 4.1 在 SPS 中多写一位 HRD 标志。原版 libde265 1.1.3 能解码，FFmpeg 7.1.5 的 `trace_headers` 报 `rbsp_stop_one_bit` 错误，libde265-rs v0.1.2 也拒绝该流。写入端保持 VUI 计时开启，以首帧估计名义帧率（时基和时长须在正 32 位有符号范围内，帧率在 1 到 1,000 之间，超出时名义值取 25），实际逐帧时长始终来自 `stts`。
- 在 Linux x86-64 上额外将 Rust 的解码后端换成 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，原版仍用 libde265 1.1.3。修复后，48 份 HEIC 合成文件和 1 份公开动画的无损重编码文件在 1、4 线程下都与原解码结果一致。单独拆出 49 条画面和 24 条 Alpha 码流交叉解码，原生平面也逐字节一致。
- x265 4.0（build 212）的 `encoder_encode` 要求输出图像指针数组。桥接层对该版本单独适配。用本地构建的 8 位 `libx265.so.212` 验证了单帧、帧间引用、透明度、延迟输出、静图编码和高位深不可用时的错误返回。上表使用 4.1。
- libheif 1.23.7 的 [AVIF 序列编码器](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/codecs/avif_enc.cc)每帧刷新临时配置。末帧不含序列头时，Alpha 的 `av1C` 可能保留单色、采样标志 0/0 和位置 2。实测重现于 8、10、12 位。Rust 仅对已关联的 Alpha 轨、四字节配置和对应临时字段尝试恢复。首个码流序列头必须确认单色、档次、位深及尺寸，后续每帧继续核对。静图和主画面的校验不变。

## 复跑

在 Linux 小端主机使用项目的原生依赖及固定上游版本。第一组只用现场生成的像素。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/interop.py --check --trace-hevc
cargo test --locked -p heif-core --test sequence_writer
cargo test --locked -p heif-heic -p heif-avif --features encode --lib sequence_encode
```

`--trace-hevc` 需要带 `trace_headers` 的 FFmpeg，可省略此选项单跑互读。第二组使用已按 [HEIC 清单](../benchmarks/heic-public/README.md)和 [AVIF 清单](avif-sequence.zh-CN.md)准备的本地目录。`--avif-data` 指向包含 `av1-avif` 和 `libavif` 的上层目录。`--heic-data` 指向包含 `heic.fyi` 的上层目录。只保存汇总 CSV，媒体仅在临时目录中处理。

```bash
python3 benchmarks/sequence/public.py --check \
  --heic-data target/heic-public/data --avif-data target/avif-iso/official
```
