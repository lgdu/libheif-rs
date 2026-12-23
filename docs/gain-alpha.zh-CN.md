# HEIC 与 AVIF 透明 HDR

HEIC 的 ISO 21496-1 和 Apple 增益图可以保留 Alpha 合成线性 RGBA16。HEIC、AVIF 均可编码带直通或预乘底图的 ISO 增益图。需要用 libavif 解码时，**建议 sRGB8 配 Alpha8，PQ10 或 HLG10 配 Alpha10**。本次测试的 libavif 版本拒绝异位深组合。

| 验证对象 | 输入 | 结果 |
| --- | --- | --- |
| [ISO 增益图编码和合成](gain-alpha.csv) | HEIC、AVIF 各 36 份，原版 libheif 1.23.7 回读 | 两种格式各 144 组线性 RGBA16 与参考逐字节一致 |
| [Apple HEIC 透明图](gain-alpha-apple.csv) | 8 份合成图，含方向变换、独立或分块 Y8 | Alpha16 完全一致，线性 RGB16 与双精度公式最大相差 1 个码值 |
| [原生 libavif 回读](gain-alpha-libavif.csv) | 同一组 36 份 AVIF | 全部识别关联，同位深 12 份解码通过，异位深 24 份解码失败 |
| [官方 AVIF 回归](avif-official.csv) | 两个上游仓库的 251 条路径 | 247 份主图逐字节一致，4 份双方拒绝，结果与上次一致 |

## 调用方式

两个编解码 crate 均在 `encode` 特性下提供以下 ISO 编码入口。将示例的 `heif_heic` 替换为 `heif_avif` 即可输出 AVIF。示例使用一张已对齐的线性 HDR 图和一张同尺寸的直通 sRGB 图。两个维度均须能被 2 整除。

```rust
use heif_heic::{
    AlphaMode, EncodeError, HdrImage, IsoAlphaInput, IsoBase, IsoEncodeOptions,
    derive_iso_gain_map, encode_iso_gain_map_with_alpha,
};

fn encode(srgb: &[u8], coverage: &[u8], hdr: &HdrImage) -> Result<Vec<u8>, EncodeError> {
    let map = derive_iso_gain_map(srgb, hdr, 3, 2)?;
    let base = IsoBase::Sdr { width: hdr.width, height: hdr.height, rgb: srgb };
    let alpha = IsoAlphaInput {
        samples: coverage,
        bit_depth: 8,
        mode: AlphaMode::Premultiplied,
    };
    encode_iso_gain_map_with_alpha(base, map.as_input(), alpha, IsoEncodeOptions::default())
}
```

- **输入**　底图始终传直通颜色。Alpha 与可见底图等大，逐行紧排，8 位用字节，10 和 12 位用小端字。覆盖率全范围无损编码。默认底图 Q90，增益图无损。可用 `IsoGainInput` 提供 Y8 或 RGB8 及参数。反向映射用 `IsoBase::Hdr` 和匹配的备用色彩描述。
- **存储**　`AlphaMode::Straight` 保持直通。`Premultiplied` 在 sRGB8 或 PQ、HLG 的 RGB10 编码域按 `round(颜色码值 × Alpha / Alpha最大值)` 计算，再进行色度降采样。Alpha 由 `auxl` 指向主图，预乘时另写反向 `prem`。增益图用直通图像计算，不能再乘 Alpha。预乘会损失低覆盖率处的颜色精度，零覆盖处的颜色不能恢复。
- **分块**　SDR 可通过 `IsoEncodeOptions.tile_size` 指定整除底图的偶数图块，宽高均至少 64。调用 `encode_iso_gain_map_with_alpha_and_tile_workers` 时可用 1 至 4 个任务，总线程预算为 1 至 64。蒙版按整个可见画布编码。HEIC 需要补边时用单块网格裁掉填充。PQ 和 HLG 底图只编码单块，无损模式保留量化后的 10 位 4:2:0 样本。
- **仅封装**　`heif_core::mux_iso_gain_map_with_alpha` 和 `mux_iso_gain_map_grid_with_alpha` 直接复用压缩数据。调用方须传入已经符合 `premultiplied` 标记的码流。这两个函数不会修改像素。

## 解码与合成

两种格式都提供 `decode_iso_hdr_rgba`、`decode_iso_hdr_rgba_with_threads` 与 `decode_iso_hdr_rgba_with_options`。最后一个入口可指定显示余量、输出原色及线程预算。HEIC 的 ISO 底图可用单幅 hvc1 或单层 Grid。Apple 使用 `heif_heic::decode_hdr_rgba` 或 `decode_hdr_rgba_with_threads`，要求 8 位 sRGB 传递函数的 HEVC 网格、半宽半高的 Y8 增益图和显式 XMP 亮度余量。

主图、蒙版与增益图分别按自身方向解码。支持单幅蒙版、独立的单层蒙版网格，或每个颜色图块配一张蒙版。逐块预乘状态必须一致。主图与蒙版按显示坐标对齐，拒绝错指、重复和混合关联。普通 RGBA 输出沿用 [Alpha 精度策略](alpha-depth.zh-CN.md)。

合成先用原位深 Alpha 将预乘底图还原到直通编码值，再线性化、应用增益和转换原色。返回的 `HdrRgbaImage.rgba16_le` 每像素 8 字节，RGB 按 `headroom / 65535` 换算相对于 SDR 白的强度。Alpha 直接从原位深舍入到 0–65535，与显示余量无关。没有透明图时填满覆盖率。预乘输入在零覆盖处输出透明黑，直通输入可保留隐藏色。需要线性预乘缓冲区时，先保存尺寸和余量，再调用 `image.into_premultiplied_rgba16_le()`。

## 对照方法与边界

本轮在 Linux x86-64 使用 libheif 1.23.7、libde265 1.1.3、dav1d 1.5.1、x265 4.1 与 libaom 3.12.1。原版读取容器、关联、参数和像素。原版没有对应的完整 HDR 合成入口，最终显示结果采用独立公式校验。

1. [ISO 对照](../benchmarks/alpha/gain.py)组合两种格式、sRGB8 正向或 PQ10、HLG10 反向、8/10/12 位 Alpha、直通或预乘、单通道或三通道增益。共 72 份无损编码文件，含 48 份异位深。底图为 128×64，Y8 增益图为 64×32，RGB8 为 54×27。后者覆盖非整数缩放，配 SDR 时底图分两块。每张图均遍历其 Alpha 的全部码值。
2. [原版读取及独立 C++ 合成](../benchmarks/avif-gain/alpha-hdr.inc)逐一检查关联、色彩、增益参数、底图和增益样本。Python 独立检查 sRGB 的 RGB8 与中性灰 PQ、HLG 的 Y10 编码域预乘，以及最终线性预乘。另用 [Rust 彩色测试](../crates/native/gain_encode/tests.rs)按浮点公式核对 Y、Cb、Cr 三个平面和 2×2 色度平均。显示目标为一档余量和 BT.2020 原色。每份文件分别用 1、4 线程输出直通与预乘 RGBA16。288 组输出同时核对原版组件和独立合成结果，不以压缩文件哈希代替像素对照。
3. [Apple 对照](../benchmarks/alpha/apple.py)用 2×2 主图网格、独立或网格增益图、8/12 位 Alpha 和两种预乘状态。两种标记复用相同的底图码值，刻意包含颜色大于覆盖率的情况以检验钳位。原版核对辅助图类型、XMP、预乘标记、Alpha、增益、兼容 RGBA8 与 RGBA10。由原版解码的组件独立按双精度复算显示值。单线程与四线程的 Rust 结果逐字节一致。
4. [libavif 1.4.2-dev](../benchmarks/alpha/gain-libavif.py) 的 `avifDecoderParse` 能识别 36 份 AVIF。24 份异位深在 `avifDecoderNextImage` 返回 `AVIF_RESULT_DECODE_ALPHA_FAILED`。12 份同位深可还原所有 Alpha 和增益样本，原生合成与手工反预乘再调用其增益函数一致。仅翻转 `prem` 标记会改变半透明像素的 RGB。两条路径共享 libavif 的增益算法，不能据此推断与 Rust 输出完全相同。例如 10 位 Alpha 的 820 在 libavif 转为 52531，默认整数换算为 52530。非零增益偏移也会让 libavif 在零覆盖处保留非黑颜色。
5. [官方 AVIF 样本](avif-alpha.zh-CN.md)中 av1-avif 有 170/172 份主图一致，libavif 有 77/79 份一致，各有 2 份双方拒绝。29 份带 Alpha 的主图按原位深全部一致。另按任务分别检查 15 份增益图候选，11 份增益和显示均一致，4 份双方拒绝。4 份透明 PQ 的单线程与四线程对照及 [19 份 RGBA8 转宽字](avif-alpha-precision.csv)也保持原结果。

本轮新增透明 HEIC 均为合成夹具，尚缺原生实拍的透明增益图。尚未支持网格自身的 `clap`、子图块变换，以及 `tmap` 显式声明尺寸且主图自身带 `clap` 的组合。编码限 ISO 21496-1 v0 和 8 位增益纹理，未实现 Apple 私有 XMP 写入、线性 HDR 背景合成或嵌套网格。普通 RGBA 的[背景合成](background.zh-CN.md)另有验证。本轮为功能验证，未测性能。

## 复跑

先按[原版构建说明](benchmarks.zh-CN.md)准备包含 HEVC 和 AV1 的 libheif，安装支持 8/10/12 位的编解码器。以下命令在仓库根目录执行。生成的测试图只用于本地验证。

```sh
bash benchmarks/alpha/check.sh
cmp target/alpha-oracle/gain-alpha-apple.csv docs/gain-alpha-apple.csv
python3 benchmarks/alpha/gain-libavif.py --output target/alpha-oracle/gain-alpha-libavif.csv
cmp target/alpha-oracle/gain-alpha-libavif.csv docs/gain-alpha-libavif.csv
```

libavif 检查另需 CMake、pkg-config、NumPy 和 dav1d。脚本可通过 `--archive` 使用本地固定版本源码包。251 条官方样本的固定来源、取样与验证命令见[公开样本说明](../benchmarks/avif-gain/README.md)。
