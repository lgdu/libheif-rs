# 叠加图、独立辅助层与跨色域合成

本批在 Linux x86-64 上使用 libheif 1.23.7、libde265 和 dav1d 验证 HEIC 与 AVIF。默认叠加输出直接与 libheif 对照。线性光叠加和 HDR 显示合成由测试程序用原版解码的分量另算参考值。线程预算设为 1 和 4，用于检查像素一致性。本批没有测量性能和峰值内存。

| 对照表 | 覆盖范围 | 结果 |
|---|---|---|
| [叠加图派生输入](overlay-derived.csv) | 72 份文件，180 次放置 | 直接回读，RGB8 全部一致，另有 48 份高位深 RGB 一致 |
| [多层辅助图](aux-graphs.csv) | 192 份，含 168 份 ISO 增益图 | 原生平面和交错输出一致，336 组线性 RGB16 或 RGBA16 逐字节一致 |
| [增益图裁剪](gain-crop.csv) | 94 份，含 12 份多层 Apple Y8 | 裁剪后的增益样本和 HDR 合成逐字节一致 |
| [跨色域叠加](overlay-gamut.csv) | 72 份文件，每份输出 3 个目标色域 | 默认输出和原版一致，216 组线性 RGBA16 对双精度参考最大误差为 1 个码值 |

## 将 Grid 和 iden 直接放入叠加图

将已有的独立编码图块放入 `DerivedItem` 列表，再将该列表作为 `OverlayItem::Derived` 传给 `mux_overlay_graph`。图块的压缩包和 `av1C` 或 `hvcC` 保持不变。每个派生输入单独从 1 开始编号。外层画布通过该列表在叠加图中的 ID 引用它。同一图层可以出现在多个画布，或在同一画布放置多次。

在 `heif-avif` 启用 `encode`。在 HEIC 上可将导入改为 `heif_heic`。示例中画布两次放置同一个 `iden`，其下的 Grid 也重复使用一个编码图块。

```rust
use heif_avif::{encode_lossless, HdrPrimaries, OverlayDecoder};
use heif_core::{mux_overlay_graph, DerivedItem, OverlayItem, OverlayLayer};

fn main() {
    let tile = encode_lossless(&[48, 96, 144].repeat(64 * 64), 64, 64).unwrap();
    let graph = [
        DerivedItem::Identity { input: 2, transforms: &[] },
        DerivedItem::Grid { size: (128, 64), inputs: &[3, 3], transforms: &[] },
        DerivedItem::Coded(&tile),
    ];
    let file = mux_overlay_graph(&[
        OverlayItem::Canvas {
            size: (160, 96),
            background: [0; 4],
            layers: &[OverlayLayer { id: 2, x: -8, y: 0 },
                      OverlayLayer { id: 2, x: 32, y: 32 }],
            transforms: &[],
        },
        OverlayItem::Derived(&graph),
    ]).unwrap();
    let decoder = OverlayDecoder::new(&file, true).unwrap();
    let rgb = decoder.decode_rgb().unwrap();
    let linear = decoder.compose_linear(HdrPrimaries::DisplayP3, 1.0, 4).unwrap();
    assert_eq!((rgb.width, rgb.height), (160, 96));
    assert_eq!(linear.rgba16_le.len(), 160 * 96 * 8);
}
```

72 份对照覆盖 Grid、iden、Grid 引用 iden、iden 引用 Grid、Grid 与透明编码图并列、跨画布共享输入。最后两种情况下，派生图层本身仍须不透明。每个画布最多 5 次放置，每条叠加路径含根项最多 3 层。每次重复放置都计入展开后的工作量。

## 主图、Alpha 与增益图分别分层

`mux_derived_with_graphs(base, alpha, gain)` 接收三个互相独立、以第一项为根的图像列表。单个编码项也能作为一个列表。每层先处理自身属性，最后按显示坐标关联。

| 参数 | 形式 | 约束 |
|---|---|---|
| `base` | `&[DerivedItem]` | 同一图内统一编码、采样、位深与色彩描述 |
| `alpha` | `Some((&mask_items, premultiplied))` 或 `None` | 8、10 或 12 位单色，显示尺寸和底图一致。已预乘的输入才设置标记 |
| `gain` | `Some((&gain_items, &metadata, alternate_nclx))` 或 `None` | ISO 21496-1，写入 Y8 或 RGB8。单通道与三通道分别校验缩放和元数据 |

用 `ImageIndex::derived_primary_graphs` 读取底图、遮罩和预乘关系。对于 ISO 文件，若 `has_derived_gain()` 返回真，使用 `derived_iso_gain_map()` 读取多层增益图。独立编码和普通单层增益网格继续用 `iso_gain_map()`。路由提示不能代替解析和资源检查。整图入口 `decode_planar_with_alpha`、`decode_rgba`、`decode_wide_rgba`、`decode_iso_gain_map`、`decode_iso_gain_map_rgb`、`decode_iso_hdr` 和 `decode_iso_hdr_rgba` 自动选择适用路径。

[192 份文件](aux-graphs.csv)中，96 份底图为单个编码项，96 份为双层 Grid。仅 Alpha 分层 72 份，仅增益图分层 72 份，两者同时分层 48 份。上述分组描述哪些辅助层采用嵌套结构，其他辅助层可能是独立编码图。12 位 Alpha 共 168 份，直通与预乘各半。Y8、RGB8 增益图各 84 份，分别从 72×64 和 63×56 放大到 144×128。SDR、PQ 和 HLG 底图各 64 份。原版解码底图和辅助层，独立 C++ 合成器计算显示参考值。

各图不共享压缩叶节点，重复引用按路径累计。多层图按路径限制 32 层和 32 次变换。展开后总访问数上限为 1,000，累计数据上限为 256 MiB，裁剪前单项和累计像素上限分别为 142,606,336 和 570,425,344。实际分配还取决于位深、并发与临时画布。

## 独立增益图的裁剪

`crop_index` 记录增益图上 `clap` 相对于 `irot`、`imir` 的位置。先按属性顺序裁剪和变换，再选择插值与显示合成路径。底图和增益图不共享方向。对彩色增益图先处理原生平面，避免在奇数色度起点把整图 RGB 裁剪当作参考值。

独立图共 82 份，含 78 份 ISO 和 4 份 Apple。28 份为 Y8，30 份为 RGB8，20 份从 4:2:0 或 4:2:2 转为 RGB8，4 份为 AVIF RGB10。18 份 HLG 还带 12 位 Alpha。四种顺序包含仅裁剪、先裁剪后旋转、先旋转再裁剪和镜像、先镜像和旋转再裁剪。另有 12 份 Apple Y8 增益图使用 `iden → hvc1`、`Grid → iden → hvc1` 或 `iden → Grid → hvc1`，每种核对四种顺序。使用 `ImageIndex::derived_apple_gain_map()` 读取多层增益图结构。Apple 只验证了普通 HEIC Grid 主图与这些辅助层的解码和合成，未验证嵌套主图或嵌套 Alpha 组合，也不写入 Apple XMP。

[94 份裁剪对照](gain-crop.csv)共 53 份 HEIC、41 份 AVIF。分别设置 1 和 4 线程的 188 次验证，增益样本和最终 RGB16 或 RGBA16 全部逐字节一致。

## 选择合成方式

| 入口 | 合成空间及输出 |
|---|---|
| `decode_rgb`、`decode_wide` | 复现 libheif 1.23.7 的不透明背景和编码值运算 |
| `compose` | 对编码值做 SourceOver，识别预乘并保留背景透明度 |
| `compose_linear(target, headroom, threads)` | 独立解析各图层的色彩信号，在指定 D65 原色下线性合成，返回直通小端 RGBA16 |

线性入口支持 sRGB、Display P3 和 BT.2020 原色。先在编码域解除预乘，再按各自的传递函数线性化，转换原色并在线性空间预乘和叠加。子画布在父画布中复用时保留负分量和高光，直到最终写出才裁切。没有颜色声明的画布背景沿用第一层的色彩描述。输入原色无法确定时会报错，AVIF 的 PQ 输入在未指定原色且没有 ICC 时沿用 BT.709 默认值。HLG 限 BT.2020。ICC 限支持的矩阵与曲线配置。原色冲突、无法解释的传递函数、带显式 NCLX 传递函数的自定义 ICC 曲线会被拒绝。

`headroom` 是 1 至 128 的线性比值。1 表示 SDR 白对应 65535，4 表示 4 倍 SDR 白对应 65535，Alpha 始终单独按 0 至 65535 输出。PQ 和 HLG 采用 203 cd/m² 参考白，HLG 使用 1000 cd/m² 参考显示器。该入口不做显示设备的色调映射。

[跨色域测试](../benchmarks/grid/gamut.py)逐层用 libheif 解码合成素材。独立 NumPy 参考根据原色 xy 坐标和 D65 白点求解 RGB→XYZ 矩阵，使用双精度运算。72 份文件覆盖两种格式、8/10/12 位、四组原色与传递函数组合，以及不透明、直通、预乘输入。CSV 每份文件有三行，分别对应三个目标色域。默认输出直接比较原版像素，线性路径单独记录 RGB 和 Alpha 的最大绝对误差。测试素材为已知码值和容器 NCLX 声明的合成图。

## 原始样本回归

| 样本 | 本轮结果 |
|---|---|
| [官方 AVIF 251 份](avif-official.csv) | 247 份主图逐字节一致，含 29 份透明图。其余 4 份双方拒读，不计作成功解码 |
| 同批 15 份增益图候选 | 11 份的增益图和 HDR 输出逐字节一致，4 份双方拒读。候选是 251 份的子集 |
| [异位深与 Alpha 精度](avif-alpha-precision.csv) | 19 行结果未变，另复核 4 份透明 HDR 在 1 和 4 线程下的 RGBA16 |
| [本地 iPhone 实拍 HEIC](../benchmarks/grid/photos.py) | 15 张整图的 RGB8 和原生 YUV 一致，702 个图块的完整及可见区域均一致 |

原始文件的测试检查已有解码路径的回归。手机原图为网格主图，不能据此推断手机相机能直接生成嵌套叠加文件。

## 复跑

使用 [CI 的依赖](../.github/workflows/ci.yml)，从仓库根目录运行。各文件只使用合成数据。手机实拍回归单独运行，原图不会写入仓库。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/alpha/check.sh
bash benchmarks/grid/build.sh
out=target/alpha-oracle
python3 benchmarks/grid/overlay_derived.py --output "$out/overlay-derived.csv"
python3 benchmarks/grid/nested_aux.py --graphs-output "$out/aux-graphs.csv"
python3 benchmarks/grid/gain_crop.py --output "$out/gain-crop.csv"
OPENBLAS_NUM_THREADS=1 /usr/bin/python3 benchmarks/grid/gamut.py --output "$out/overlay-gamut.csv"
for table in overlay-derived aux-graphs gain-crop overlay-gamut; do
  cmp "$out/$table.csv" "docs/$table.csv" || exit 1
done
```
