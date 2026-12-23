# HEIC 与 AVIF 单层网格

两种格式共用 `GridDecoder` 和 `GridEncoder`。可以按显示坐标单独解码图块、按任意顺序逐块编码，也可以直接读写整幅图像。原生 YUV、主图裁剪和子图块变换详见[原生平面与跨块插值](grid-native.zh-CN.md)。网格不需要增益图。编码入口需要开启 `encode` 特性。

## 读取图块

```rust
use heif_avif::{Background, GridDecoder};

fn read_tile(file: &[u8], x: u32, y: u32) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let grid = GridDecoder::new(file, true)?;
    let (left, top, _, _) = grid.tiling().visible_rect(x, y).ok_or("tile outside grid")?;
    let tile = grid.decode_visible_tile_rgba(x, y)?;
    Ok(tile.composite_at(Background::CHECKERBOARD, (left, top))?.rgb)
}
```

此例适用于 8 位底图。HEIC 改用 `heif_heic`。在一幅图内读取多块时复用同一个解码器。坐标从左上角的 (0, 0) 起算，单位为图块。构造时传 `true` 应用主图和子图块的变换，传 `false` 按编码方向访问。忽略变换时要求编码尺寸本身也能覆盖画布。构造阶段解析容器及图块范围，像素解码推迟到实际读取。

| 需求 | 接口与约定 |
| --- | --- |
| 布局和索引 | `tiling()` 给出可独立解码的布局。`color_tiling()` 与 `tile_id(x, y)` 查询底图自身的网格和项目 ID。`heif_core::Grid::tile` 按原始坐标查找图块 |
| 完整图块 | `decode_tile` 返回不透明 RGB8。`decode_tile_rgba` 保留 Alpha 和预乘标记。两者包含图块内的边缘填充 |
| 可见图块 | `decode_visible_tile` 和 `decode_visible_tile_rgba` 只返回画布范围。用 `visible_rect` 定位画布矩形，用 `visible_crop` 定位完整图块内的裁剪矩形 |
| 高位深 | `decode_tile_wide` 和 `decode_visible_tile_wide` 接受 `WideFormat`、`AlphaPrecision`。存在蒙版时需要 RGBA 输出。8 位 RGBA 另有 `_with_precision` 入口 |
| 不同的 Alpha 布局 | 当蒙版无法按同一坐标逐块解码时，沿用原版的整图回退，`tiling()` 返回 1×1。此时单次解码会分配整幅画布 |
| 原版整图输出 | `decode_rgb_like_libheif()` 和 `decode_wide_like_libheif(format)` 适用于不透明 8/10/12 位。需要先升采样的旋转或镜像会跨块插值，因此可能需要额外的整图缓冲区 |

**偏移的含义**　没有主图裁剪时，libheif 1.23.7 的布局接口在填充移到左侧或顶部时报告边缘图块可见的余数。Rust 的 `left_offset` 和 `top_offset` 保留该行为。例如宽 239、块宽 96 的图像经水平镜像后，左侧块只有 47 像素可见，实际裁掉 49 像素。拼接时直接使用上述两个矩形，避免把 47 当成裁切量。

**旋转和采样**　原版对部分奇数 4:2:0 画布先做整图双线性升采样，再旋转或镜像。独立的偶数图块不会经过同一步骤。在本节无主图裁剪和子块变换的 8 位 4:2:0 用例中，Rust 的常规 `decode` 与可见块拼接保持一致。需要复现原版整图输出时，显式选择 `decode_rgb_like_libheif`。本轮 14 组差异均来自这条路径。

## 整图和逐块写入

```rust
use heif_heic::{EncodeError, GridEncodeOptions, GridEncoder};

fn write_grid() -> Result<Vec<u8>, EncodeError> {
    let options = GridEncodeOptions { tile_size: (96, 64), ..Default::default() };
    let mut grid = GridEncoder::new(239, 117, options)?;
    for y in (0..grid.rows()).rev() {
        for x in (0..grid.columns()).rev() {
            let (w, h) = grid.tile_dimensions(x, y)?;
            let rgb = vec![80; (w * h * 3) as usize];
            grid.add_tile(x, y, &rgb)?;
        }
    }
    grid.finish()
}
```

- **整图**　`encode_grid(rgb, w, h, options)` 和 `encode_grid_rgba(rgba, w, h, premultiplied, options)` 接受紧排 RGB8 或 RGBA8。预乘标记描述已提供的样本。默认图块 512×512、颜色 Q90、Alpha 无损、单线程。可在 1–64 的线程预算内用 1–4 个 `tile_workers` 并行处理图块。
- **逐块**　`GridEncoder::new_rgba` 可建立透明网格。每次 `add_tile` 同步编码一块，保留压缩样本。允许传完整图块或仅传边缘可见区域，后者复制最右列和最底行。越界、重复和长度错误不会占用新位置。`remaining()` 返回尚缺的块数。过早调用 `finish()` 会返回错误，仍可继续补块。此接口仍需保留所有压缩块和最终文件。
- **仅封装**　`heif_core::mux_grid` 与 `mux_grid_with_alpha` 接收按行排列、尺寸和格式一致的规范单图文件，复用压缩数据。透明网格需要同布局的全范围单色蒙版。可独立选择 8/10/12 位覆盖率。若目标解码器是 libavif，建议底图与蒙版同位深。
- **采样**　像素编码的图块宽高均为不小于 64 的偶数。HEIC 有损及偶数画布的 AVIF 有损默认使用 4:2:0。AVIF 画布任一轴为奇数时，有损网格用全范围 4:4:4 以满足 MIAF 子采样尺寸限制。无损颜色用 GBR。仅封装入口遇到不满足约束的 AVIF 压缩图块会报错。

`encode_grid_planar` 和 `encode_grid_planar_with_alpha` 支持单色和三种 YUV 采样。原生图块按是否携带 Alpha 选用 `GridEncoder::add_planar_tile` 或 `add_planar_tile_with_alpha`。原生 AVIF 子采样输入需自行满足画布对齐要求。

普通网格编码最多 256 行、256 列、999 块不透明图或每个平面 499 块透明图。封装仍受 1000 个图像项、100 个不同属性及 256 MiB 文件限制。用 [`finish_with_transforms`](grid-custom.zh-CN.md) 按顺序写入主图或子块的裁剪、旋转和镜像。仍限单层主图，未实现嵌套网格和原文件就地编辑。

## 双向核对

Linux x86-64，原版 libheif 1.23.7，libde265 1.1.3、dav1d 1.5.1、x265 4.1 和 libaom 3.12.1。逐项记录见[合成数据](grid-interop.csv)、[官方文件](grid-official.csv)与[独立 libavif 回读](grid-libavif.csv)。

| 输入 | 布局对照 | 图块对照 | 结果 |
| --- | ---: | ---: | --- |
| 原版写入的 34 份文件 | 68 | 408 | 每份分别按编码与显示坐标读取。布局、偏移、ID、完整图块及整图兼容输出全部一致 |
| Rust 写入的 36 份文件 | 36 | 216 | 串行、并行与逐块，覆盖两种格式、RGB、直通与预乘、Q80 与无损。图块和整图逐字节一致，Alpha 无损，颜色无损时也核对原始输入 |
| 官方可读 AVIF 中的 11 份网格主图 | 11 | 75 | 覆盖 8/10 位、独立 Alpha、重复和逆序引用，图块和整图逐字节一致 |

原版的两种写法为 `heif_context_encode_grid` 和 `heif_context_add_grid_image` 配合 `heif_context_add_image_tile`。前者在 v1.23.7 的[头文件](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_tiling.h)与[实现](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_tiling.cc)中行列参数顺序不同。对照程序按实现传入 3 列、2 行。后者分别构造 239×117 和 238×116 的画布，覆盖全部八种方向。

[验证程序](../benchmarks/grid/check.py)反向读取每块，逐个核对 ID 和未裁剪的像素。再核对可见区域、重叠与缺口，以及裁剪后拼接和整图的差别。`stitched_equals_full_ref` 记录原版逐块与整图的语义差异。`compat_full_equal` 在本批 104 组中只对 8 位不透明图的显式兼容入口记录。原生 libavif 对 18 份 Rust 写入的奇数画布全部严格解码成功，和 Rust 的 RGB、Alpha 及预乘标记一致。

上游 HEVC、AV1 网格回归的 451×461 渐变图、128×128 图块、右下补零、7 个采样点和每通道容差 15 已在 [Rust 逐块测试](../crates/native/grid_builder.rs)中核对。编码器生命周期与原版不同，矩阵标作部分移植。该批测试没有性能门槛。

## 复跑

先按[基准构建说明](benchmarks.zh-CN.md)准备原版。前两条命令只使用生成的图像。第三条从[固定版本的官方样本](../benchmarks/avif-gain/README.md)中筛选可读的网格主图，最后一条构建独立的 libavif 参考。

```sh
bash benchmarks/grid/build.sh
python3 benchmarks/grid/check.py --output target/alpha-oracle/grid-interop.csv
python3 benchmarks/grid/check.py --data target/avif-iso/official --output target/alpha-oracle/grid-official.csv
python3 benchmarks/grid/libavif.py --output target/alpha-oracle/grid-libavif.csv
```
