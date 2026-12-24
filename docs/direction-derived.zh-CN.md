# 独立图像的方向与多层派生图

对照版本为 libheif 1.23.7。以下结果来自 HEIC 和 AVIF 功能回归。线程数设为 1、4 是为了检查输出是否一致。这里没有测量速度和峰值内存。

| 文件 | 数量 | 验证范围 |
|---|---:|---|
| [独立编码图](orientation.csv) | 384 | Rust 写 240 份，原版写 144 份。双方直接互读，逐项核对变换、尺寸、平面和交错输出 |
| [Grid 或 iden 主图配辅助层](nested-aux.csv) | 96 | Rust 写，双方读。24 份仅 Alpha、24 份仅增益图、48 份两者都有 |
| [二至三层叠加图](overlay-nested.csv) | 120 | Rust 写的 72 份双方直接读取。原版写的 48 份双方均拒读，另作品牌修正实验 |

## 方向写入与读取

在 `heif-avif` 或 `heif-heic` 启用 `encode`。下面的示例先用 Exif 方向 6 写入顺时针旋转 90°，再展示如何复用压缩数据，在旋转后的坐标系内裁剪。

```rust
use heif_avif::{decode, encode_lossless, encode_with_orientation, EncodeMode};
use heif_core::{mux_image_with_transforms, GridTransform};

fn main() {
    let rgb: Vec<u8> = (0..95 * 63 * 3).map(|i| (i * 17) as u8).collect();
    let oriented = encode_with_orientation(&rgb, 95, 63, EncodeMode::Lossless, 6).unwrap();
    let image = decode(&oriented).unwrap();
    assert_eq!((image.width, image.height), (63, 95));

    let single = encode_lossless(&rgb, 95, 63).unwrap();
    let ops = [
        GridTransform::Rotate(3),
        GridTransform::Crop { left: 1, top: 3, width: 60, height: 90 },
    ];
    let file = mux_image_with_transforms(&single, None, false, &ops).unwrap();
    let cropped = decode(&file).unwrap();
    assert_eq!((cropped.width, cropped.height), (60, 90));
}
```

- `GridTransform::from_exif_orientation` 将 1–8 映射到 HEIF 属性，不额外生成 Exif 数据块。`Rotate` 的单位是逆时针四分之一圈。`Mirror(0)` 上下翻转，`Mirror(1)` 左右翻转。每个图像项至多写一项裁剪、旋转与镜像。
- 对像素输入可用 `encode_with_transforms`、`encode_planar_with_transforms`、`encode_rgba_with_transforms` 和 `encode_planar_with_alpha_and_transforms`。对已有规范单图用 `mux_image_with_transforms`。可选 Alpha 须为同编码、同几何的单色图，位深可以不同。预乘标志只描述传入的样本。
- 操作坐标从去掉编码器补边后的可见区域开始计算。有补边又有显式裁剪时合成一个 `clap`，保留裁剪在方向操作中的位置。需要 MIAF 时应把裁剪放在旋转或镜像之前。
- 读取时 `ImageIndex::coded_transforms` 给出方向列表及裁剪的插入位置。独立主图与 Alpha 各自应用有序属性，色度起点不对齐时按原版升采样。平面、借用、缓冲复用和交错入口共用变换逻辑。`decode_depth` 也按深度图自身的变换顺序输出。宽通道 Alpha 默认保留原始精度，和原版逐字节比较时显式选 `AlphaPrecision::Libheif`。

[384 份对照](orientation.csv)中，8、10、12 位各 128 份，Exif 1–8 各 42 份，先裁剪和先旋转各另测 24 份。168 份不透明图另核对 RGB8。直通与预乘各 108 份，其中共 60 份 Alpha 与色彩位深不同。Rust 写入的 240 份还逐项核对编码配置和压缩包。空字段表示该项不适用。

另对 4 份官方 AVIF 和 15 张 iPhone HEIC 分别抽取一个中心编码图块，每块复用原压缩数据生成 8 个方向和 2 种裁剪顺序。190 份均核对了变换顺序、显示尺寸、采样、完整原生平面与 RGB8。该项只验证图块重封装，未复制原图元数据或 HDR 辅助层。整图回归独立运行，手机照片不入库。

## 嵌套 Grid 和身份派生图上的 Alpha 与 ISO 21496-1

`mux_derived_with_auxiliaries(items, alpha, gain)` 复用[派生项列表](grid-derived.zh-CN.md)及压缩数据。第一项是主图，每个引用用从 1 开始的 ID。

- `alpha` 接受 `Some((&mask, premultiplied))`。遮罩为 8、10 或 12 位单色图，要求与最终显示尺寸一致。整图解码用 `decode_planar_with_alpha`、`decode_rgba` 或 `decode_wide_rgba`。
- `gain` 接受 `Some((&gain_file, &metadata, alternate_nclx))`。增益图按自身尺寸解码，底图和增益图的顺序由 `tmap` 的两个输入确定。根据是否有 Alpha 选 `decode_iso_hdr` 或 `decode_iso_hdr_rgba`，也可用对应的 `_with_options` 入口。
- 读结构用 `ImageIndex::derived_primary_with_alpha` 和 `iso_gain_map`。本批支持在根项关联独立辅助图。子项和 `DerivedDecoder` 的逐项读取仍限不透明输入。后续的[多层辅助图接口](auxiliary-graphs.zh-CN.md)支持独立增益图裁剪、嵌套遮罩和增益图。暂未提供一次接收多层原始像素的编码接口。

[96 份文件](nested-aux.csv)中，Grid 引用 Grid、iden 引用 Grid 各 48 份。8 位 SDR、10 位 PQ 和 10 位 HLG 各 32 份。直通与预乘的 12 位 Alpha 各 36 份。Y8 增益图为 72×64，RGB8 为 63×56，分别放大 2 倍和 16/7 倍至 144×128。72 份含增益图的样本用原版解码各分量，由独立的 C++ 标量计算合成参考值。1 和 4 线程下的 144 组线性 RGB16 或 RGBA16 均逐字节一致。此项不代表原版能自动完成整张图的 HDR 合成。

## 嵌套叠加图与品牌

`mux_overlay_graph` 按从 1 开始的编号连接 `OverlayItem::Canvas` 和 `OverlayItem::Coded`。第一项为输出画布。使用 `OverlayImage::nested` 查看子画布。含根项最多 3 层，每个画布限 1–5 次放置，重复引用按展开次数计入预算。子画布先合成和变换，再放入父画布。默认输出与原版一样不透明，`OverlayDecoder::compose` 可保留覆盖度。不透明 Grid 或 iden 输入另支持[直接封装和跨色域合成](auxiliary-graphs.zh-CN.md)。

[嵌套对照](overlay-nested.csv)覆盖 2、3 层各 60 份，展开为 1,560 次放置，含 80 份高位深和 12 份 Grid 输入。libheif 1.23.7 给这批多层文件附加了 `miaf`，其派生项依赖顺序不符合 ISO/IEC 23000-22 第 7.3.11 节。双方均拒绝原始的 48 份文件。测试仅在副本的 `ftyp` 中把该品牌替换成 `avif` 或 `heix`，不改引用、属性和像素负载。副本的结构与像素均可对齐。库不会自动改写输入或关闭品牌校验。

查看 CSV 时先看 `unmodified` 列。`both-decode` 为原文件通过，`both-reject-miaf-order` 为原文件被双方拒绝。后一类的相等列只描述品牌修正后的副本。`miaf_replaced_with` 记录所用品牌。

## 复现

在安装了 [CI](../.github/workflows/ci.yml) 所列原生依赖的 Linux 环境，从仓库根目录执行。生成的对照只使用合成数据。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/alpha/check.sh
bash benchmarks/grid/build.sh
out=target/alpha-oracle
python3 benchmarks/grid/orientation.py --output "$out/orientation.csv"
python3 benchmarks/grid/nested_aux.py --output "$out/nested-aux.csv"
python3 benchmarks/grid/overlay.py --output "$out/overlay.csv" --nested-output "$out/overlay-nested.csv"
for table in orientation nested-aux overlay overlay-nested; do
  cmp "$out/$table.csv" "docs/$table.csv" || exit 1
done
```
