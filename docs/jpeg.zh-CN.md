# P11.2　JPEG 静图与 Motion JPEG 动画

在 HEIF 中读取和写入 `jpeg` 主图，在 `pict` 或 `vide` 轨中处理 `mjpg` 样本描述。`heif-jpeg` 默认使用 libjpeg-turbo 编解码，启用 `ffmpeg` 后可显式选择 FFmpeg 的 MJPEG 软件解码器。`heif-core` 仍然不依赖原生库。

## 使用方式

```rust
use heif_jpeg::{DecoderBackend, SequenceEncoder, SequencePlays, DEFAULT_QUALITY};

fn animated(file: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let frame = heif_jpeg::decode_planar_with_backend(file, DecoderBackend::Auto)?;
    let mut writer = SequenceEncoder::new(
        frame.width.try_into()?, frame.height.try_into()?,
        1000, SequencePlays::Finite(2), frame.source_color, DEFAULT_QUALITY,
    )?;
    writer.push_frame(&frame, 100)?;
    writer.push_frame(&frame, 250)?;
    Ok(writer.finish()?)
}
```

- `encode`、`decode` 处理紧密排列的 RGB8。`encode_planar`、`decode_planar` 处理单色或 Y、Cb、Cr 平面。编码支持全范围 8 位，彩色使用矩阵 6，可选 4:2:0、4:2:2、4:4:4。质量范围为 0–100，原版默认值为 50。100 仍有损。
- `inspect` 和 `coded_size` 分别检查完整 JPEG 包的标记和单包 SOF 尺寸。`encode_packet`、`decode_packet` 用于裸码流。`SingleImage::Jpeg` 和 `SequenceConfig::JpegSized` 可分别写入图像项和样本描述的 `jpgC` 前缀。完整包省略该属性。独立表流还可用 SOI、EOI 包裹 DQT 和 DHT，在 Rust 测试中与完整包对照。
- `JpegTrack::parse` 和 `decode_sample` 按物理样本读取纯 JPEG 轨。`heif-sequence` 的 `jpeg` 功能支持多格式播放。`SequenceDecoder::set_jpeg_backend` 独立选取 JPEG 后端，`seek_frame` 与 `seek_timestamp` 按显示时间线定位。显式选择缺失的后端会返回错误。
- libjpeg-turbo 跟随原版 JPEG 插件的扫描行处理方式，彩色返回 4:2:0。FFmpeg 保持码流的色度采样。对照时双方使用相同的解码路径，两个插件之间的色度结果可能不同。

## 双向互读

在 Linux x86-64 用 libheif 1.23.7 单独构建 JPEG 编码、JPEG 解码和 FFmpeg 解码插件。libjpeg-turbo 为 2.1.5，FFmpeg 为 7.1.5。比较程序检查原版版本和两个插件 ID。原有 HEIC 与 AVIF 基线安装保持独立。所有新增媒体由测试程序生成并在临时目录内使用。

| [互读输入](jpeg-interop.csv) | 组合数 | 比对画面 | Rust 跳转次数 |
|---|---:|---:|---:|
| 原版和 Rust 各写 4 档质量，另测 Rust 灰度、420、422、444 的完整包与拆分头 | 32 | 32 | 0 |
| 原版写 1 组、Rust 写 4 组全帧内动画，时长 100、250、400，播放两轮 | 20 | 120 | 240 |
| Rust 写 `pict`、`vide` 轨，描述 1 → 2 → 1，宽 64 → 96 → 64，切换两套 `jpgC` | 8 | 48 | 96 |
| Rust 写 HEVC → JPEG → HEVC，分别用顺序帧和重排 B 帧，两种 JPEG 描述 | 8 | 352 | 704 |
| 合计 | 68 | 552 | 1,040 |

每组对照同时检查宽高、平面布局、逐帧时长、完整可见 Y/Cb/Cr 字节和结束位置，结果全部一致。动画在相同输入上请求 1 和 4 线程。JPEG 每包独立解码，Rust 的 MJPEG 上下文使用 1 线程。混合轨的 `auto` 选默认 HEVC 与 JPEG 解码器，`ffmpeg` 在两种描述上均用 FFmpeg。另在 Rust 集成测试中交叉组合 HEVC、JPEG 后端。每帧按逆序分别跳转至帧号和该帧最后一个时钟刻度，核对物理样本索引、PTS、时长、平面、像素和色彩标记。

[编码对照](jpeg-encoding.csv)固定相同的全范围 4:2:0 输入。原版按默认设置编码质量 50，另显式测试 0、90、100。四个 65×47 静图和一条 64×64 三帧动画，共 7 个 JPEG 包逐字节相同。四个静图容器大小一致。质量 90 的动画压缩负载均为 6,301 字节。两端均写入全帧内编码约束 `ccst`。Rust 还保留 19 字节的 `colr`，并在 `stco` 中为三个块多写两个偏移量，共多 27 字节。摘要覆盖静图的完整包，或按顺序以小端 32 位长度分隔的动画包。大小列只统计压缩负载或整个容器。

## 切换和无输出

| 条件 | 观测 |
|---|---|
| 两轮正常切换 | 每轮 10 个 HEVC 样本、两个 JPEG 样本、10 个 HEVC 样本。离开描述时释放旧解码状态，回到相同 HEVC 描述时重新建立参考帧。含 B 帧的输出和顺序帧一致。 |
| [模拟解码器始终不出图](jpeg-budget.csv) | JPEG 只允许 1 包。先交 10 个 HEVC 包后仍允许 1 个 JPEG 包，第 12 次提交前停止。原版和 Rust 的提交总数分别为 1、11。 |
| 真实截断包 | 首个 JPEG 缺失 EOI 时返回错误，继续迭代不会提交后续样本。显式定位到下一 JPEG 或后续 HEVC 可恢复。 |
| [HEVC 仅解码参考帧](jpeg-hidden.csv) | 额外 4 组有差异。`ctts` v1 的偏移 `INT_MIN` 只允许标在 HEVC 样本上。每轮 22 个物理样本中第 5 和 17 个只参与解码。Rust 两轮交付 40 帧、1,600 刻度，原版交付 44 帧、1,760 刻度。 |

最后一项独立于解码器无输出上限。测试直接检查 `ctts` 的位置和偏移，原版 44 帧与无标记对照流相同。按标记筛出 40 帧后，每个插件和线程组合的可见像素、时长都一致，Rust 另通过 320 次跳转。保留 HEVC 的非显示语义，未将这 4 组计入上表。

扩展构建运行原版 [sequence_no_decoder_output](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_no_decoder_output.cc) 的 8 个用例及 [jpeg_coded_size](https://github.com/strukturag/libheif/blob/v1.23.7/tests/jpeg_coded_size.cc) 的 2 个用例，全部通过。Rust 补齐其中 4 个 JPEG 相关根用例，含无效 SOF 和逐样本 64×48 → 320×240 尺寸检查。原版的模拟包只有 HEVC AUD 或 JPEG SOF。测试工具另给模拟文件补齐单位矩阵、轨道时长和尺寸、本地数据引用，调整偏移，确认媒体字节未变。原版模拟插件和 Rust 计数器读取相同副本，Rust 使用实际样本描述映射和生产代码 `SequenceDecodeBudget`。真实码流测试独立运行。

## 公开样本与边界

重新生成的 13 张回归表共 1,918 条记录与前一版相同。[106 份 HEIC 集合](heic-public.zh-CN.md)中 207 项主图检查有 203 项相同、3 项共同拒读、1 项 AVIF 对照仅原版通用入口接受。[251 份官方 AVIF](avif-official.csv)有 247 份相同、3 份共同拒读、1 份仅 Rust 接受。另复核 11 份 AVIF 动画及 HEVC 动画的逐帧与跳转结果。[P11.1](decoder-backends.zh-CN.md) 的 114 组插件对照、608 个静图组合和 46 个动画组合保持原记录。公开集合用于检查既有路径，JPEG 互读统计单独使用生成的 HEIF 样本。

目前覆盖 8 位不透明主图与动画。独立 JFIF 文件不走 HEIF 文件入口。CMYK、高位深、派生 JPEG、方向与裁剪、独立透明静图及 ICC 色彩管理尚未在此入口验证。OPPO 私有增益图继续沿用其单独的解码路径。该批没有更新性能数据。

## 复跑

```sh
sudo apt-get install -y build-essential cmake pkg-config libjpeg-dev libturbojpeg0-dev \
    libaom-dev libdav1d-dev libde265-dev libx265-dev libavcodec-dev libavutil-dev
cargo test --locked -p heif-jpeg --all-features
cargo test --locked -p heif-sequence --all-features --test jpeg
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build-jpeg.sh
python3 benchmarks/sequence/jpeg.py --check
```

默认输出目录为 `target/jpeg-interop`。可通过 `JPEG_WORK` 和 `--work` 指向同一个目录。`--check` 逐字节核对四张 JPEG 表。更换平台或依赖版本时，省略该选项仍会强制核对同环境的原版结果和已知差异。公开样本沿用 [P10 复跑方法](p10-regression.zh-CN.md#复跑)。
