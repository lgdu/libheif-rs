# RGBA 背景合成与原版兼容

通常使用 `RgbaImage::composite` 或 `WideImage::composite`。两者在输入的 RGB 编码域中合成，按预乘状态处理颜色，复用像素缓冲区并返回不透明 RGB。背景应当与图像使用相同的原色和传递函数。没有自动色彩管理或 HDR 色调映射。

```rust
use heif_avif::{Background, decode_rgba};

fn preview(file: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let image = decode_rgba(file)?;
    let bg = Background::Solid([0xffff, 0xffff, 0xffff]);
    Ok(image.composite(bg)?.rgb)
}
```

- `Background::Solid` 接受三个全范围 16 位码值，按输出位深取高位。
- `Background::CHECKERBOARD` 默认用白色、0xCCCC 灰色和 16 像素方格。`Background::Checkerboard { primary, secondary, square_size }` 自定义颜色和方格边长。左上角使用第二色，边长为零时整幅使用第一色。
- `image.composite_at(bg, (left, top))` 按全图显示坐标选择方格，避免逐块处理时在接缝处重新开始。示例见[随机图块读取](grid.zh-CN.md)。
- 宽字输出使用 `image.composite(AlphaMode::from(premultiplied), bg)`，其中关联标记由 `decode_wide_rgba` 返回。宽字的位深和字节序保持不变。

## 三种使用场景

| 目标 | 接口 | 行为 |
| --- | --- | --- |
| 常规预览 | `composite`，默认 `CompositeMode::SourceOver` | 直通颜色乘覆盖率，预乘颜色直接参与合成。按满量程舍入 |
| 复现原版的 RGB 运算 | `composite_with_mode` 选择 `CompositeMode::Libheif` | 直接在 RGBA 上工作。原版再次乘 Alpha，结果按位深右移 |
| 复现原版开启背景的解码结果 | `decode_planar_with_alpha(file)?.composite_libheif(bg)` | 按源采样和位深模拟解码转换，返回 `CompositeImage::Rgb8` 或 `CompositeImage::Wide`。目前限全范围 NCLX 1/13/6、同位深的 8/10/12 位输入 |

令最大码值为 M，覆盖率码值为 A。默认直通模式将 `(前景 × A + 背景 × (M − A)) / M` 舍入到最近整数。预乘模式将分子的第一项换为 `min(前景, A) × M`。原版 RGB 运算对两种标记都使用直通公式的分子，再右移 n 位，相当于除以 M + 1 后向下取整。因而全不透明白色也可能减 1。

原版 1.23.7 的[背景算子](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/alpha.cc)会针对单色源把背景转换为亮度。普通彩色路径可先转换为 RGB、合成、转回 YCbCr，再转换到请求的输出，这会引入舍入与色度重采样。另一条路径直接丢弃 Alpha。本轮 8 位 4:2:2、4:4:4 共 32 组开启背景后的公开解码输出与关闭背景时完全一致。只有显式使用 `AlphaImage::composite_libheif` 才会重现这一行为。

## 对照

[192 组数据](alpha-background.csv)包含 HEIC、AVIF，单色、4:2:0、4:2:2、4:4:4，8/10/12 位，直通与预乘，以及默认棋盘格、纯色、自定义 7 像素棋盘格和零边长棋盘格。每份 64×64，Linux x86-64 小端。

| 核对方式 | CSV 字段 | 一致组数 |
| --- | --- | ---: |
| 默认合成与 Python 独立浮点计算后舍入 | `source_over_equal` | 192/192 |
| RGB 兼容运算与原版编译对象中的 RGB 算子 | `rgb_operator_equal` | 192/192 |
| 原生平面兼容入口与公开 `heif_decode_image` 开启背景后的结果 | `pipeline_equal` | 192/192 |
| 仅做 RGB 合成与公开解码路径的差异诊断，单色用亮度背景 | `public_decode_equal` | 48/192 |

最后一行用于说明转换顺序的影响，全部一致项来自单色源。彩色输入需要完整的原生平面兼容入口才能复现原版结果。逐块坐标、边界覆盖率和无效布局另有 Rust 单测。

在仓库根目录运行 `bash benchmarks/libheif/build.sh` 准备原版，再运行以下命令。[对照程序](../benchmarks/alpha/background.py)使用原版构建的 CMake 编译数据库和未修改的目标文件。

```sh
python3 benchmarks/alpha/background.py --output target/alpha-oracle/alpha-background.csv
cmp target/alpha-oracle/alpha-background.csv docs/alpha-background.csv
```
