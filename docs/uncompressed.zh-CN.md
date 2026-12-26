# P11.3　非压缩静图与动画

`heif-core` 用 Rust 实现 ISO/IEC 23001-17 的分量布局、打包与解包。入口为 [`uncompressed`](../crates/heif-core/src/uncompressed.rs) 和 [`UncompressedTrack`](../crates/heif-core/src/sequence/mixed.rs)。基础读写无需原生编解码器。静图通用压缩单独启用 `heif-core/compression`。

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
- **通用压缩**　静图可按整图、每块或每行独立使用 Deflate、zlib 和 Brotli。校验 `cmpC` 与 `icef` 的数量、偏移和尺寸，按未压缩布局限制膨胀。按块或块内行分流时，读取目标块只解压相关单元。整图单流含多块时只支持整图解码。行流限完整采样、无块尾填充的布局。按每块的行数等分存储字节流，兼容上游平面 RGB 文件。
- **多分量**　按 [原版公式](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_encode_multicomponent.cc)独立生成期望值，核对重复单色分量、整数、浮点及复数。Bayer 的 `cpat` 单列滤色位置和增益。原版的三个虚拟颜色定义没有像素缓冲区，输出只包含一个实际采样平面。

[上游实跑记录](uncompressed-upstream.csv)来自 32 个 `uncompressed_*` 目标的 181 条 Catch2 运行记录。生成器会把一个源码用例展开为多条记录。[兼容性矩阵](compatibility/test-cases.csv)按源码根用例计数，本批完整移植 14 项，部分移植 57 项。完整项包括 12 个多分量用例和两个动画用例。仅比较原生平面、尚未复现全部句柄或转换断言的用例保留部分状态。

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

单个原始样本和全部输出平面各限 256 MiB，最多 256 个分量定义与 65,536 个图块。支持单像素块和单样本块。尚缺多 Y 交错、跨像素块、逐像素通用压缩、压缩动画、逐块追加、派生图、去马赛克和传感器校正。重写验证针对可见分量和已支持的属性，文件字节及任意外部元数据不保证保留。C ABI 另在 P12 验收。

## 复现

在仓库根目录执行。Linux 测试使用小端 CPU、Rust 1.85 以上、Python 3、CMake 的 Unix Makefiles、C++20，另需[对照构建](../benchmarks/sequence/configure-decoders.sh)列出的开发包和 zlib、Brotli 开发包。脚本复用项目固定的上游源包，单独构建带实验分量接口的原版库。测试媒体留在工作目录。

```sh
cargo test --locked -p heif-core --test uncompressed
cargo test --locked -p heif-core --features compression --test uncompressed
cargo test --locked -p heif-sequence --test uncompressed
bash benchmarks/sequence/build-uncompressed.sh
python3 benchmarks/sequence/uncompressed.py --check
```

静图及动画公共集合复用 [P10 回归](p10-regression.zh-CN.md)的前 9 组。106 条公开 HEIC 集合路径、251 条官方 AVIF 路径共 13 张表、1,918 行与既有结果逐字节一致，保留控制样本和已知拒读差异。
