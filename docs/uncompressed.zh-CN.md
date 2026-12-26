# P11.3 与 P11.9　非压缩静图与动画

[P11.12](backend-parameters.zh-CN.md) 复现 `interleave` 的声明默认值与通用接口拒绝行为。指定实际布局时使用 `Layout.interleave`。

[P11.11 后端参数](backend-parameters.zh-CN.md)增加版本化参数复制和整图、分块的选项优先级验证。

`heif-core` 用 Rust 实现 ISO/IEC 23001-17 的分量布局、打包与解包。入口为 [`uncompressed`](../crates/heif-core/src/uncompressed.rs) 和 [`UncompressedTrack`](../crates/heif-core/src/sequence/mixed.rs)。基础读写无需原生编解码器。静图通用压缩单独启用 `heif-core/compression`。

## P11.9 上游断言复核

[34 个原版测试目标](uncompressed-suites.csv)在 Linux x86-64 小端、启用非压缩和实验性 API 的 libheif 1.23.7 上全部通过，未跳过。原有 [32 个 `uncompressed_*` 目标](uncompressed-upstream.csv)的 181 条 Catch2 记录加上 `component_descriptions` 和 `pixel_data_types` 各 6 条，共 193 条运行记录、119,513 个原版断言。

[兼容性矩阵](compatibility/test-cases.csv)按源码统计 147 个根用例，其中 135 个属于 `uncompressed_*`，另 12 个来自两组分量测试。此前 14 个已移植、57 个部分移植、76 个未移植。本轮补齐后 147 个均有 Rust 语义检查，另列 [62 条分支和参数生成器](compatibility/test-details.csv)。Rust 的错误枚举、类型化返回值、借用切片与上游 C 接口的表示方式不同，C ABI 由 P12 单独验证。

| 范围 | Rust 检查 |
|---|---|
| 容器属性 | [23 个盒用例](../crates/heif-core/tests/uncompressed_box.rs)覆盖读写、长度、版本、类型和文本转储。区分盒级表示和解码器支持的像素布局。 |
| 原始像素 | [解码及编码检查](../benchmarks/sequence/uncompressed_pixels.rs)重建上游颜色图，按像素核对 85 份输入的平面、位深、步长、图块和适用的 RGB 转换。另测输入平面、空白网格和分块填入。 |
| 分量和类型 | [组件描述](../crates/heif-core/tests/component_descriptions.rs)覆盖重复分量、滤色阵列及原生平面。用 5 份 HEIC/AVIF 样本在解码前后核对 ID、深度和 Alpha，其中 3 份通过 [MiniImage](../crates/heif-core/src/mini.rs) 的 `mif3/mini` 专用入口读取。该入口限版本 0、隐式 AV1 或 HEVC、默认方向和整数 SDR。 |
| Grid、混合位深与颜色 | [原版输入回放](../crates/heif-core/tests/uncompressed_upstream.rs)覆盖读取顺序、可见区、分量冲突、8 种 Alpha、独立位深和 36 种混合交错输入。4 组 Bayer 和 1 组白底合成与[原版输出](../benchmarks/sequence/uncompressed_colors.cc)逐字节相同。 |
| 存储与压缩 | [块访问检查](../crates/heif-core/src/uncompressed/tiles_tests.rs)对照 `idat`、读取区间和次数、行填充预算、压缩单元长度、逻辑分块和错误类别。 |
| 编码边界 | [交错输入](../crates/heif-core/src/uncompressed/input.rs)拒绝额外独立 Alpha，平面 RGB 可添加 Alpha。[HEIC 和 AVIF](../crates/native/unc_encode.rs) 拒绝直接编码 10/8/8 位 YCbCr，统一位深可无损回读。 |

[本地回放脚本](../benchmarks/sequence/capture-uncompressed.sh)只重新链接指定的 12 个上游 Catch2 测试对象。记录读取函数收到的原始字节后，原样转交原版。292 次调用按组去重后共 65 份输入，重复调用用于校验不同顺序和选项。摘要对组内按调用顺序排列的 SHA-256 二进制值再做一次 SHA-256。RGB 参考输出按[脚本顺序](../benchmarks/sequence/uncompressed_audit.py)去掉行填充后同样计算。原图和解码像素均留在本地构建目录。

### 独立编码输入

[26 组编码对照](uncompressed-inputs.csv)从上游测试的原始像素公式重新构造。Rust 编码的全部文件均能用原版无损读回。原版编码后有 22 组保持输入，4 组无 Alpha 的 9、10、12、13 位大端 `RRGGBB` 出现差异。两端解码同一份原版文件的结果仍然一致。

[libheif 1.23.7 的块编码路径](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/codecs/uncompressed/unc_encoder_rgb_block_pixel_interleave.cc#L96-L110)把大端输入直接当成本机 `uint16_t` 打包。例如 10 位蓝色 `[0, 0, 1023]` 在本次小端测试机上回读为 `[0, 63, 771]`。Rust 按声明字节序取值。回归表分别保存输入与原版回读的分量摘要，避免把原版编码偏差作为 Rust 的期望像素。

## 双向互读

以 libheif 1.23.7 为参照。[182 份输入](uncompressed-interop.csv)包含 166 份 `unci` 静图与 16 份 `uncv` 动画。两端 252 张可见图像的宽高、分量顺序、数值类型、位深、分量尺寸、有效字节和帧时长逐项一致，累计核对 106,660,560 个分量字节。静图全部由 Rust 重写，原版回读逐字节一致。动画比较两端独立写出的文件，并对相同输入交叉解码。

| 输入来源 | 静图 | 动画 | 核验重点 |
|---|---:|---:|---|
| [上游测试数据](https://github.com/strukturag/libheif/tree/v1.23.7/tests/data) | 85 | 0 | 79 份布局样本与 6 份通用压缩文件，记录各源文件 SHA-256 |
| [原版静图编码测试](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_encode.cc) | 26 | 0 | 含灰度、Alpha、RGB、YCbCr、9 到 16 位、大小端、分块和版本 1 简写 |
| 原版分量及滤色测试 | 17 | 0 | 11 份四分量单色、1 份 16/14 位、3 份混合精度 RGB、2 份 Bayer |
| [原版对照程序](../benchmarks/sequence/uncompressed_reference.cc) | 1 | 3 | 常规 RGB、奇数高度 4:2:0、四块 RGB |
| [Rust 生成程序](../benchmarks/sequence/uncompressed.rs) | 37 | 13 | 12 种布局、2 种简写、11 种分量类型、12 种压缩组合和一次描述往返切换 |

14 份常规动画各有 3 帧，时长为 100、250、400 个媒体刻度，播放两轮。另两份上游边界样本各有 1 帧。原生接口验证全部 86 帧。通用播放器覆盖其中 74 帧，按帧号和帧末时间戳逆序跳转共 148 次，对照顺序解码结果、PTS、时长及样本号。RGBA8 与 RGB16 轨保留在原生接口，避免丢弃 Alpha 或降低精度。

- **奇数高度**　[原版样本](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_sequence_odd_chroma.cc#L309)的 128×129 亮度配两张 64×64 色度平面。解码后色度为 64×65，最后一行补零。对照首尾及全部原生字节，同时检查 RGBA8 尺寸。兼容读取仅限偶数宽、奇数高、单块、分量交错的 4:2:0，长度必须正好匹配向下取整后的完整布局。可用 `decode_sample_with_edges(index, ChromaEdge::Complete)` 强制要求完整色度。静图和新写出的轨道使用向上取整的尺寸。
- **分块**　[四块样本](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_sequence_tiles.cc#L337)的 4×4 RGB 每个位置均有独立值。上游用计数读取器验证读取量。Rust 直接借用样本切片，测试遍历偏移，确认整帧 48 个字节各访问一次。单独解码的每块再与整图对应位置对照。
- **通用压缩**　静图可按整图、每块、每行或每个字节对齐的交错像素独立使用 Deflate、zlib 和 Brotli。校验 `cmpC` 与 `icef` 的数量、偏移和尺寸，按未压缩布局限制膨胀。按块或块内行分流时，读取目标块只解压相关单元。跨块压缩流按一个逻辑块暴露，读取坐标 (0,0) 返回整图。行流限完整采样、无块尾填充的布局。按每块的行数等分存储字节流，兼容上游平面 RGB 文件。
- **多分量**　按 [原版公式](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_encode_multicomponent.cc)独立生成期望值，核对重复单色分量、整数、浮点及复数。Bayer 的 `cpat` 单列滤色位置和增益。原版的三个虚拟颜色定义没有像素缓冲区，输出只包含一个实际采样平面。

## 使用示例

```rust
use heif_core::{SequencePlays, UncompressedTrack};
use heif_core::uncompressed::{Image, Layout, SequenceEncoder};

fn roundtrip() -> Result<(), heif_core::ItemError> {
    let mut layout = Layout::rgb(8, false);
    layout.columns = 2;
    let mut image = layout.blank(64, 32)?;
    image.planes[0].fill(128);
    let still = image.encode()?;
    assert_eq!(Image::decode(&still)?, image);

    let mut enc = SequenceEncoder::new(64, 32, 1000, SequencePlays::Finite(2), layout, None)?;
    enc.push_frame(&image, 100)?;
    image.planes[1].fill(200);
    enc.push_frame(&image, 250)?;
    let file = enc.finish()?;
    let track = UncompressedTrack::parse(&file)?;
    assert_eq!(track.decode_frame(1, 1)?, image);
    Ok(())
}
```

分量位于 `Image::planes`，顺序与 `uncC` 一致。每个样本紧密占用向上取整的字节数，内存使用小端。非整字节的高位清零，有符号值保留指定位宽的补码。复数按实部、虚部排列，两部分各自转换字节序。`Image::encode()` 对完全匹配的 RGB8、RGBA8 默认优先使用 `rgb3`、`rgba` 简写。`encode_with_short_form(false)` 强制写完整的 `cmpd` 和 `uncC`。

- 原生单块读取使用 `PrimaryItem::decode_uncompressed_tile`。原始样本可用 `Layout::decode_packet`、`Layout::decode_tile` 和 `Image::encode_packet`。支持按分量、像素、混合、行和图块分量交错。分块须等分画布并对齐色度边界。
- 单描述动画用 `SequenceEncoder`。多描述用 `SequenceWriter` 和 `SequenceConfig::UncompressedSized`。每个样本按所选描述检查尺寸与长度。测试覆盖宽度 16 → 24 → 16、交错方式和块数变化。另有 [AV1、HEVC 及未压缩样本切换](../crates/heif-sequence/tests/uncompressed.rs)的 Rust 集成测试。
- 通用 `heif_sequence::SequenceDecoder` 支持同位深 8/10/12 位无符号单色、RGB、4:4:4、4:2:2、4:2:0。RGB 映射为矩阵 0 的 GBR 平面。其他布局用原生接口。

- `GridReader::parse` 读取由 `unci` 构成的主图，`decode_tile` 只读所选块。`decode` 默认严格校验。`decode_recovering` 仅对短缺的非压缩图块保留空白并返回坐标，无符号 Alpha 填满，其他数值类型置零并提示。格式冲突仍然报错。此入口不处理变换或独立辅助图。
- `Image::demosaic_rgb` 对单位增益 2×2 Bayer 做双线性插值后转换位深。`to_sdr8` 逐分量降位深，不做色调映射。`composite_rgb8` 支持先分别降深再合成直通 Alpha，`composite_rgb16` 要求四个 16 位无符号平面。
- `Image::decode_with_byte_budget` 约束原始样本（含填充）与输出平面字节之和。它不计元数据、压缩器工作区或分配器开销，不能用作进程峰值内存限制。

单个原始样本和全部输出平面各限 256 MiB，最多 256 个分量定义与 65,536 个图块。支持单像素块和单样本块。尚缺多 Y 交错、跨像素块、压缩动画、增量写文件、复杂派生图和传感器校正。重写验证针对可见分量和已支持的属性，文件字节及任意外部元数据不保证保留。C ABI 另在 P12 验收。

## 复现

在仓库根目录执行。回放使用 GNU ld 和小端 Linux CPU、Rust 1.85 以上、Python 3、CMake 的 Unix Makefiles、C++20，另需[对照构建](../benchmarks/sequence/configure-decoders.sh)列出的开发包和 zlib、Brotli 开发包。脚本复用项目固定的上游源包，单独构建带实验分量接口的原版库。测试媒体留在工作目录。

```sh
cargo test --locked -p heif-core --test uncompressed
cargo test --locked -p heif-core --features compression --test uncompressed
cargo test --locked -p heif-sequence --test uncompressed
bash benchmarks/sequence/build-uncompressed.sh
bash benchmarks/sequence/test-uncompressed.sh
```

静图及动画公共集合复用 [P10 回归](p10-regression.zh-CN.md)的前 9 组。106 条公开 HEIC 集合路径、251 条官方 AVIF 路径共 13 张表、1,918 行与既有结果逐字节一致，保留控制样本和已知拒读差异。
