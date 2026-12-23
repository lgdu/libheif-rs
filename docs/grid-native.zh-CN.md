# HEIC 与 AVIF 网格原生平面

两种格式均可按原生位深读写单层网格。解码器先处理每个子图块的裁剪和方向，再拼接 Y、Cb、Cr 平面，最后按属性关联顺序处理主图。跨图块的色度插值发生在拼接之后。这个顺序决定了接缝两侧哪些色度样本参与运算。

## 使用方式

以下例子读取无透明度的 AVIF，保留底图采样与位深。写入需要 `encode` 特性和受支持的色彩信息。HEIC 使用 `heif_heic` 的同名接口。

```rust
use heif_avif::{EncodeMode, GridDecoder, GridEncodeOptions, encode_grid_planar};

fn repack(file: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let grid = GridDecoder::new(file, true)?;
    let image = grid.decode_planar()?;
    let options = GridEncodeOptions {
        tile_size: (256, 256),
        color: EncodeMode::Lossless,
        threads: 4,
        tile_workers: 2,
        ..Default::default()
    };
    Ok(encode_grid_planar(&image, options)?)
}
```

此例重新编码显示后的样本。需要保留编码包时，参见[压缩图块封装](grid.zh-CN.md)。上述两个入口都不自动保留原文件的 Exif、ICC 或原始变换链。

| 操作 | Rust 接口 |
| --- | --- |
| 读取原生整图 | `decode_planar`、`decode_planar_with_threads`、`decode_item_planar`，或在已打开的 `GridDecoder` 上调用 `decode_planar` |
| 复用或借用 | `decode_planar_into`、`with_decoded_planes` 及线程版本。网格先组装画布，回调中的行借用画布。短缓冲区保持原值 |
| 原生透明整图 | `decode_planar_with_alpha`、`decode_item_planar_with_alpha`、`with_decoded_alpha_planes`。复用两个缓冲区且保留 Alpha 位深时使用 `decode_planar_with_native_alpha_into` |
| 原生图块 | `decode_tile_planar` 返回完整块，`decode_visible_tile_planar` 只返回可见部分。两者均有 `_with_alpha` 版本 |
| 原版整图 RGB | `GridDecoder::decode_rgb_like_libheif()` 返回 RGB8，`decode_wide_like_libheif(WideFormat::RgbLe)` 保留 10 或 12 位。两者均要求不透明输入 |
| 从整图写入 | `encode_grid_planar(&PlanarImage, options)` 或 `encode_grid_planar_with_alpha(&AlphaImage, options)` |
| 从独立块写入 | `GridEncoder::new_planar(width, height, format, options)`、`add_planar_tile(x, y, &tile)`、`finish()`。透明图使用 `new_planar_with_alpha` 和 `add_planar_tile_with_alpha`。允许乱序提交，第一块确定色彩描述 |

### 输入与输出限制

- 支持 8、10、12 位单色、4:2:0、4:2:2 和 4:4:4。拥有所有权的平面按 Y、Cb、Cr 顺序紧排，单色只存 Y。10/12 位存储在小端 16 位字的低位。借用视图使用本机字节序。Alpha 独立使用 8/10/12 位，预乘标记描述输入已有的关联方式。
- 编码支持全范围 NCLX 1/13/6，另支持有限范围 10 位 4:2:0 BT.2020 PQ 和 HLG（9/16/9、9/18/9）。各平面独立复制最右列及最底行补边。默认颜色 Q90、Alpha 无损。无损请显式选择 `EncodeMode::Lossless`。
- 图块两轴均为至少 64 的偶数。原生 AVIF 4:2:0 要求画布宽高为偶数，4:2:2 要求宽度为偶数。需要奇数宽度时可使用 4:4:4 或单色。网格容量限制同[普通网格](grid.zh-CN.md)。
- 当前支持单层主图。所有子图块在自身变换后须具备相同尺寸和可拼接的采样布局。支持[透明原生图块乱序写入、有序变换属性与 ISO 增益图合成](grid-custom.zh-CN.md)。暂不支持混合采样或嵌套网格。PQ、HLG 的原生样本核对不代表已做色调映射。

## 裁剪、方向与插值

`Grid::tile_dimensions()` 返回子块变换后的公共宽高。`Grid::display_dimensions()` 返回最终可见宽高。`grid_crop` 将带符号偏移和分数尺寸换算成当前坐标系中的整数窗口，与画布求交。非法分母、空交集和无法覆盖画布的布局会返回错误。`GridDecoder::new(file, false)` 忽略主图和子图块的变换，要求编码尺寸本身也能覆盖原始画布。

原版的图块布局查询保留了主图裁剪前的宽高，偏移量还可能包含裁剪终点。用 `tiling().visible_size()` 分配最终画布，用 `visible_rect(x, y)` 定位，用 `visible_crop(x, y)` 从完整图块取样。完全被裁去的图块仍可按 ID 读取，两个可见矩形均返回 `None`。

4:2:0 从奇数行或列起裁、4:2:2 从奇数列起裁，以及部分旋转或镜像，都会使原采样网格无法对齐。此时按原版顺序将色度双线性升采样到 4:4:4，并保留位深。有限范围图像还要匹配原版的色彩转换和容器属性覆盖顺序。每块单独解码时看不到相邻图块的样本，因此局部插值不能保证复现整图接缝。需要原版整图结果时使用原生整图或上述两个显式兼容入口。它们可能额外分配完整的原生画布和升采样缓冲区。

## 对照结果

Linux x86-64 小端，原版 libheif 1.23.7。原生对照通过公开 `heif_decode_image` 保留原生采样和色彩描述，完整块调用 `heif_image_handle_decode_image_tile`，可见部分再调用 `heif_image_crop`。比较每行有效字节、尺寸、采样、位深、方向、图块 ID 和偏移。RGB 输出另外请求原版的交错像素。

| 用例 | 对照结果 |
| --- | --- |
| [300 组不透明网格](grid-native.csv) | 两种格式各 150 组。96 组 8 位、124 组 10 位、80 组 12 位。原生平面和 RGB8 全部一致，204 组高位深 RGB 全部一致 |
| 裁剪、旋转和镜像 | 1,232 个完整块及 1,232 个可见区域全部一致。76 组高位深发生 4:4:4 转换，其中 60 组发生在主图、16 组发生在子图块 |
| 编码回读 | 28 组整图无损和 28 组乱序逐块无损均还原输入。另有原版写入的 16 组，分两种格式各八种方向。以上均含在 300 组内 |
| [透明网格](grid-native-alpha.csv) | 12 组含 8 组异位深，直通与预乘各 6 组。整图、48 个完整块与 48 个可见区域的颜色、Alpha 及关联标记一致 |
| [官方 AVIF](avif-official.csv) | 251 份中 247 份主图像素一致、4 份双方拒绝。29 份透明图均匹配。另有 15 份增益图候选，11 份增益图及合成结果一致、4 份双方拒绝处理增益 |
| [官方网格原生平面](grid-native-official.csv) | 11 份主图含 5 份透明图。44,377,344 个 YUV 字节和 1,248,000 个 Alpha 字节一致。Rust 单线程与 4 线程一致。另有 [75 块交错输出](grid-official.csv) |
| 本地 iPhone 实拍 HEIC | 15 张 2400 万和 4800 万像素原图，核对 RGB8 及原生 YUV 的整图、702 个完整图块和相应可见区域。仅保留汇总 |

裁剪和方向组合使用合成网格，测试程序只替换属性关联和画布描述，不重编码样本。整图、图块和可见区域分别验收，未要求所有局部插值拼接都与整图相同。对照表空字段表示该用例不适用。本轮为功能回归，无耗时或内存门槛。

## 复跑

按[原版构建说明](benchmarks.zh-CN.md)准备参考库。官方文件使用[固定版本与清单](../benchmarks/avif-gain/README.md)。以下命令从仓库根目录执行，输出写在忽略目录内。

```sh
bash benchmarks/grid/build.sh
python3 benchmarks/grid/native.py --output target/alpha-oracle/grid-native.csv --alpha-output target/alpha-oracle/grid-native-alpha.csv
python3 benchmarks/grid/check.py --data target/avif-iso/official --output target/alpha-oracle/grid-official.csv
python3 benchmarks/grid/official.py --data target/avif-iso/official --output target/alpha-oracle/grid-native-official.csv
```

实拍测试单独运行。将 `HEIC_DIR` 指向本地 8 位不透明 HEIC 网格目录。一次只处理一张照片的一种输出，给临时目录预留约 1 GiB。脚本只打印进度和累计数量。

```sh
cargo build --release --locked --manifest-path benchmarks/grid/Cargo.toml --target-dir target/alpha-oracle
python3 benchmarks/grid/photos.py "$HEIC_DIR"/*.heic
```
