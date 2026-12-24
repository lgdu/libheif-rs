# HEIC 和 AVIF 的嵌套 Grid 与身份派生图

`iden` 从一个输入继承像素，可以单独裁剪、旋转或镜像。Grid 将多个输入按行拼接。两者都可继续作为上一级的输入。每层先取得子项变换后的画面，再拼接、裁掉网格边缘填充，最后按该层属性的关联顺序应用 `clap`、`irot` 和 `imir`。把所有裁剪合并到最后会改变像素位置。

## 读取和封装

下例使用已启用 `encode` 的 `heif_avif`。换成 `heif_heic` 也可以运行。输入编号从 1 开始，第一项是主图。第 3 项把第 4 项放在两个位置，文件只写一次该码流。

```rust
use heif_avif as codec;
use heif_core::{DerivedItem::{Coded, Grid, Identity}, GridTransform::Rotate, mux_derived};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tile = codec::encode_lossless(&[127; 64 * 64 * 3], 64, 64)?;
    let file = mux_derived(&[
        Grid { size: (128, 128), inputs: &[2, 2], transforms: &[] },
        Identity { input: 3, transforms: &[Rotate(1)] },
        Grid { size: (128, 64), inputs: &[4, 4], transforms: &[] },
        Coded(&tile),
    ])?;
    let d = codec::DerivedDecoder::new(&file, true)?;
    let child = d.tile_id(1, 0)?;
    let inner = d.image().node(child).unwrap().inputs[0];
    assert_eq!(d.item_tile_id(inner, 1, 0)?, 4);
    let part = d.decode_item_visible_tile_planar(inner, 1, 0)?;
    assert_eq!((part.width, part.height), (64, 64));
    let full = codec::decode_planar_with_threads(&file, 4)?;
    assert_eq!((full.width, full.height), (128, 128));
    Ok(())
}
```

- 只读结构时使用 `heif_core::DerivedImage::parse` 或 `ImageIndex::derived_image(id)`。`nodes()` 按子项在前的顺序返回去重后的节点，`inputs` 保留原始顺序和重复 ID。独立编码图和单层网格继续支持 `PrimaryImage::parse`。
- `DerivedDecoder::for_item` 可选择可见派生项。对根节点及其隐藏输入使用 `item_tiling`、`item_tile_id` 和 `decode_item_planar`。图块索引从左上角的 (0, 0) 开始，始终相对于当前项。Grid 返回直接子项 ID。`iden` 和编码图只暴露一个图块，查询 Grid 图块 ID 会报错。
- `decode_item_tile_planar` 返回完整图块，包含当前项的方向变换。当前项的裁剪只影响 `decode_item_visible_tile_planar`。用 `visible_rect` 查画布位置，用 `visible_crop` 查图块内部区域。完整图块可以包含边缘填充，完全裁掉的区域无可见图块。
- `new(data, false)` 逐层跳过变换，仍校验变换元数据。原始图块若尺寸不一致或不能覆盖网格，会拒绝该读取模式。对照表使用开启变换的显示坐标。
- 整图使用 `decode`、`decode_planar` 或 `decode_wide`。支持借用回调和复用平面缓冲区。整图变换及色度插值可能分配中间画布。随机读取会校验全部可达元数据，只向编解码器提交所选分支的码流。

## 范围和资源限制

`DerivedDecoder` 按 ID 读取不透明 HEVC 或 AV1 图。[整图入口及 mux_derived_with_auxiliaries](direction-derived.zh-CN.md) 另支持在根项关联独立 Alpha 和 ISO 增益图。写入要求所有输入来自相同编码格式、采样、位深和色彩描述的规范单图文件。每个 Grid 的输入在各自变换后必须等大且采样一致。可用 `encode_planar` 或 `encode_lossless` 先编码各个独立输入。封装不会重新压缩，也不宣称多层文件符合 MIAF。[mux_derived_with_graphs](auxiliary-graphs.zh-CN.md) 允许 Alpha 和 ISO 增益图各自使用多层派生图。暂不支持在 Grid 或 iden 内放置叠加图及任意现有文件的原位修改。[叠加图解码](overlay.zh-CN.md)可以读取不透明 Grid 和 iden 输入。

每条路径最多 32 层派生项和 32 次变换。展开重复引用后最多访问 1,000 个图像项，累计数据最多 256 MiB。裁剪前单项不超过 142,606,336 像素，展开后合计不超过 570,425,344 像素。实际内存取决于采样、位深、编解码器和并发数。1–64 线程是预算，首块确定格式后根据子树路径像素数限制并发，多块并行时下层串行处理。

## 原版对照与回归

Linux x86-64 上用 Rust 生成文件，由 libheif 1.23.7 的公开接口独立读取。每种格式使用单色 8 位、4:2:0 的 8 和 10 位、4:2:2 的 12 位、4:4:4 的 10 和 12 位。每种输入覆盖七种结构，包括连续身份变换、身份图引用网格、网格混排编码图与身份图、重复引用和三层嵌套。见[逐组 CSV](grid-derived.csv)。

| 检查项 | 一致数 / 检查数 |
| --- | ---: |
| 文件结构、引用顺序、布局和 ID | 84 / 84 |
| 可见主图与隐藏子项的原生平面 | 348 / 348 |
| 完整图块 | 492 / 492 |
| 图块可见区域 | 492 / 492 |
| 整图 RGB8 | 84 / 84 |
| 高位深小端 RGB | 56 / 56 |
| Rust 整图原生平面，1 与 4 线程 | 84 / 84 |

高位深列的空白表示输入为 8 位。非 Grid 项计作一个图块。原版接口返回完整图块。两端使用相同的图块局部窗口，参考端通过 `heif_image_crop` 裁剪。另检查可见区域无重叠、无空洞，并用全范围亮度平面逐行核对放置位置。另有单元测试核对无载荷身份项、循环、重复引用的累计开销、最深可用路径、坏码流分支隔离以及变换开关。以上为功能对照，不作速度和内存达标结论。

既有文件回归与新增派生图对照分开统计。新增的嵌套结构来自合成文件。

- [251 条官方 AVIF 路径](avif-official.csv)中，247 份主图逐字节一致，4 份双方均拒绝。15 份增益图候选中 11 份一致，4 份双方均拒绝。11 份[官方网格](grid-native-official.csv)的 75 个图块全部匹配。
- 15 张本地 iPhone HEIC 的原生 YUV 和 RGB8 整图全部匹配，702 个完整图块和对应可见区域也一致。实拍原图、路径及逐张元数据不入库。

在已有[原版测试环境](grid-native.zh-CN.md)的仓库根目录运行以下命令。脚本只生成临时合成文件。

```sh
bash benchmarks/grid/build.sh
python3 benchmarks/grid/derived.py --output target/alpha-oracle/grid-derived.csv
cmp docs/grid-derived.csv target/alpha-oracle/grid-derived.csv
```
