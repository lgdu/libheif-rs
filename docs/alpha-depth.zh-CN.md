# 异位深 Alpha、预乘转换与 AVIF HDR

**需要保留精度时使用原生平面。** 颜色和 Alpha 可以独立为 8、10 或 12 位。交错 RGBA 沿用 libheif 1.23.7 的位深转换顺序。AVIF HDR 直接使用原始覆盖率。

| 对照范围 | 结果 | 参考来源 |
| --- | ---: | --- |
| [HEIC、AVIF 单图](alpha-depth.csv) | 144/144 | libheif 原生平面、标记、大小端宽字和 8 位底图的 RGBA8 |
| 其中异位深 | 96/96 | 两种格式各 6 种异位深配对，覆盖单色、4:2:0、4:2:2、4:4:4 和两种关联状态 |
| 显式预乘与反预乘 | 336/336 | 对原版的 288 个宽字和 48 个 RGBA8 结果单独计算期望值 |
| [AVIF ISO 增益图合成](alpha-hdr.csv) | 72/72 | libheif 解码及独立线性合成，18 份合成文件各测 1、4 线程和两种输出 |
| [官方 AVIF 回归](avif-official.csv) | 247 份主图一致，另 4 份双方拒绝 | 两个官方仓库的 251 条路径，对应 242 个不同摘要 |

以上为 Linux x86-64 功能测试。单图对照由 Rust 写入无损文件，Rust 与 libheif 分别解码。原版使用 C libde265 1.1.3 和 dav1d 1.5.1。每份单图为 64×64，遍历对应 Alpha 的全部码值。336 组转换中有 224 组来自异位深输入。每个输入转换一次，转换方向取决于原来的标记。未对新功能计时，历史性能数据仍适用其原始测试范围。

## 8 位底图为何会损失高位深 Alpha

libheif 1.23.7 的[升位算子](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/hdr_sdr.cc#L46-L57)要求所有平面都为 8 位。[宽字交错算子](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/rgb2rgb.cc#L172-L184)又要求颜色与透明度同深度。因此[调整 Alpha 的算子](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/alpha.cc#L441-L485)先将 Alpha 对齐到当前颜色深度。降位右移截断，升位复制高位。

对 8 位底图配 10 位 Alpha，先算 `a8 = a10 >> 2`，再算 `out10 = (a8 << 2) | (a8 >> 6)`。输入 512 到 515 都输出 514，1 到 3 都变为 0。输出有 10 个有效位，但只有 256 个不同覆盖率。此路径便于复用同位深转换，无法恢复舍弃的低位，这会减少透明渐变的层次，也会放大低透明度边缘反预乘时的误差。

| Alpha 源位深 | 可能输入值 | 底图为 8 位时的 RGBA10 输出级数 | 与直接按满量程舍入到 10 位相比的最大差值 |
| ---: | ---: | ---: | ---: |
| 10 | 1,024 | 256 | 3 |
| 12 | 4,096 | 256 | 4 |

## 接口选择

- `encode_planar_with_alpha_depth(&color, &alpha, alpha_bit_depth, options)` 独立指定单色 Alpha 位深。同尺寸、同编码、裁切相同的图片也可用 `mux_alpha` 或 `ImageCollection::set_alpha` 关联。旧编码接口仍按主图位深读取缓冲区。
- `decode_planar_with_alpha` 的 `alpha_bit_depth` 描述原始 Alpha。8 位使用字节，10 和 12 位使用小端字。代码若通过结构体字面量构造 `AlphaImage`，需要补这个字段。借用接口 `with_decoded_alpha_planes` 的两个视图分别报告位深。
- `decode_planar_with_native_alpha_into` 和带线程预算的版本返回两份布局及预乘标记，保留两者精度。原有 `decode_planar_with_alpha_into` 只有一份布局，将 Alpha 对齐到底图精度。容量不足时两个切片都不写。
- `decode_rgba` 要求底图为 8 位。`decode_wide_rgba` 返回 10 或 12 位的大小端 RGBA 及关联标记。普通读取和写入均保留传入的关联方式。

## 何时执行预乘

原版 `heif_image_set_premultiplied_alpha` 只修改标记。测试在每种输出上切换标记并重新比较缓冲区。Rust 同样将设置标记和像素互转分开。下例可将输入切换为直通 RGBA8，并将宽字结果切换为预乘模式。

```rust
use heif_avif::{AlphaMode, WideFormat, decode_rgba, decode_wide_rgba};

let mut rgba = decode_rgba(&file)?;
rgba.convert_alpha(AlphaMode::Straight)?;

let (mut wide, stored) = decode_wide_rgba(&file, WideFormat::RgbaLe)?;
wide.convert_alpha(stored.into(), AlphaMode::Premultiplied)?;
```

转换就地执行，保持 Alpha 不变。令最大码值为 M，颜色为 C，透明度为 A。预乘得到 round(C × A / M)，反预乘得到 min(M, round(C × M / A))，半整数向上取整。A 为零时实际互转清零 RGB。重复请求当前模式保留全部字节，包括完全透明处的隐藏颜色。预乘量化会丢失信息，反向不保证还原。宽字的关联状态由调用方和图像一起保存。

## 预乘 HDR

`decode_iso_hdr_rgba_with_options` 读取 AVIF 的 `prem`。按原生 Alpha 精度恢复编码域的直通颜色，再线性化、应用增益并转换原色。默认输出线性直通 RGBA16。预乘输入的零 Alpha 像素输出透明黑，直通输入保留透明处的颜色。Alpha 从原位深直接按满量程舍入到 16 位。需要线性预乘时调用 `image.into_premultiplied_rgba16_le()`，保留原尺寸与显示余量。原始小端缓冲区可用 `AlphaMode::convert_rgba16_le` 转换。

18 份文件包含 8 位 sRGB、10 位 PQ、10 位 HLG 三种底图，分别与 8、10、12 位 Alpha 和两种关联状态组合。每对文件复用相同编码样本，低覆盖率的预乘输入刻意包含颜色超过覆盖率的边界。底图为 128×64，Alpha 分两块，三通道增益图为 54×28。目标为一档余量、BT.2020 原色。原版开启 NCLX 透传读取原生透明度，防止读取时提前降位。由[独立 C++ 程序](../benchmarks/avif-gain/alpha-hdr.inc)恢复直通编码并执行[合成公式](../benchmarks/heic-iso/reference.cc)，再由 Python 核验覆盖率和线性预乘。原版没有完整的同等 HDR 合成入口。

另用 Rust 测试验证镜像网格、跨块写入、非零增益偏移、共享蒙版和逐块关联。逐块 `prem` 必须全部一致且指向对应 Alpha。拒绝缺失、错指、重复或混合标记。通用 YUV 平面预乘、背景混合、HEIC 透明 HDR 和预乘增益图编码尚未覆盖。

## 可选的 libavif 模式

`decode_iso_hdr_rgba_libavif` 遵循固定版本 libavif 的输出约定。反预乘时零 Alpha 将底图颜色归零，其后的非零增益偏移仍可能产生隐藏色。10 位 Alpha 先转单精度再转 RGBA16，码值 820 得到 52531。默认 HDR 的整数归一化得到 52530。两者均保持 0 和最大码值。

此前双平台对照直接读取了 libavif 的 RGB16，透明度由原始 Alpha10 计算。本轮另在 x86-64 直接读取原生 RGBA16 第四通道。四份官方直通 PQ 样本每轮合计 480 个像素的 Alpha10 为 820，已修正兼容模式的舍入。合成检查还覆盖 1,048,576 对亮度和 Alpha 码值。异位深读写对照以 libheif 为准。

## 复测

先按[原版构建说明](../README.md#benchmark-upstream-libheif-on-linux)构建完整 libheif，并按[AVIF 增益图基准](../benchmarks/avif-gain/README.md)构建两个 AVIF 读取程序及合成样本生成器。CI 在完整原版构建完成后运行 [check.sh](../benchmarks/alpha/check.sh)，仅使用合成数据。以下命令还使用已缓存的官方样本，首次取样在 official.py 命令中追加 `--download`。

```bash
python3 benchmarks/alpha/run.py --output target/alpha-depth.csv
python3 benchmarks/avif-gain/alpha-hdr.py --work "$GAIN_WORK" --output target/alpha-hdr.csv
python3 benchmarks/avif-gain/official.py --work "$GAIN_WORK" --data "$GAIN_WORK/official" --output target/official.csv --check
python3 benchmarks/avif-gain/alpha-libavif.py --work "$GAIN_WORK" --data "$GAIN_WORK/official" --output target/alpha-libavif.csv
```
