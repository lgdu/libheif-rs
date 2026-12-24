# HEIC 和 AVIF 叠加图

`iovl` 在一个有背景色的画布上按 `dimg` 引用顺序放置图像。同一张图可多次出现，每次有独立的带符号偏移。普通解码入口按 libheif 1.23.7 的规则返回不透明画布。需要保留背景透明度或处理预乘输入时，使用 `OverlayDecoder::compose` 或显式选择 `CompositeMode::SourceOver`。

## 复用压缩图像

示例用开启 `encode` 的 `heif-avif` 制作一张小图。改用 `heif_heic` 即可测试 HEIC。已有规范单图文件时只需 `heif-core` 即可封装。

```rust
use heif_avif as codec;
use heif_core::{OverlayInput, OverlayLayer, mux_overlay};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tile = codec::encode_lossless(&[144; 64 * 64 * 3], 64, 64)?;
    let source = OverlayInput { color: &tile, alpha: None, premultiplied: false };
    let layers = [
        OverlayLayer { id: 2, x: -8, y: 0 },
        OverlayLayer { id: 2, x: 72, y: 16 },
    ];
    let file = mux_overlay((128, 80), [0; 4], &[source], &layers, &[])?;
    let reader = codec::OverlayDecoder::new(&file, true)?;
    assert_eq!(reader.layers(), layers);
    let rgba = reader.decode_rgba(codec::CompositeMode::SourceOver)?;
    assert_eq!(rgba.rgba[3], 255);
    assert_eq!(rgba.rgba[4 * 60 + 3], 0);
    assert_eq!(reader.decode_rgba(codec::CompositeMode::Libheif)?.rgba[4 * 60 + 3], 255);
    Ok(())
}
```

- 写出的主图 ID 是 1，颜色图从 2 开始按输入顺序编号，随后排列单色 Alpha 图。每个来源至少放置一次。重复使用同一 ID 时只写一份压缩数据。独立 Alpha 必须与颜色图的显示尺寸一致，可使用不同位深。`premultiplied` 仅用于已有预乘值的输入。
- 画布尺寸、RGBA16 背景和放置位置都在画布自身变换之前定义。先变换各输入，再按左上角偏移裁到画布内，从底到顶依次合成，最后按关联顺序应用画布的 `GridTransform`。若任意尺寸超过 65535 或偏移超出有符号 16 位范围，全部尺寸和偏移改用 32 位。
- `OverlayImage::parse` 和 `ImageIndex::overlay_image` 只读取结构。`OverlayDecoder::for_item` 可按 ID 选择可见叠加项。将变换开关设为 `false` 会一起跳过输入和画布变换。按顺序逐层解码，线程参数是每次解码的预算，范围 1–64。完全在画布外的输入也须能解码。

## 像素规则

首个放置的输入决定画布位深，即使它完全在画布外。支持 8、10、12 位，后续颜色图可以使用更低的位深。`decode_planar` 的结果为全范围、矩阵系数 0 的 G、B、R 三个平面，使用 I444 系列的存储布局。

| 输出 | 背景与透明度 | 像素运算 |
| --- | --- | --- |
| 普通 `decode`、`decode_wide`、`decode_planar` 或 `Libheif` | 取背景颜色高位，忽略背景 Alpha，结果不透明 | Alpha 先换算到对应颜色图的位深，再随颜色升到画布位深。即使标记为预乘，仍将源颜色乘以 Alpha。混合后除以该位深最大值并截断。 |
| `compose` 或 `SourceOver` | 保留背景 Alpha，输出非预乘颜色和覆盖度 | 使用原始 Alpha 精度，识别预乘标记，按合成后的覆盖度归一化并取最近值。 |

`decode_rgba` 用于 8 位画布，高位深可用 `decode_wide_rgba` 并选择 `WideFormat::RgbaLe` 或 `RgbaBe`。两种模式都在编码值上运算，调用方须确保各输入的原色与传递函数匹配。这里没有跨色域转换、ICC 转换或增益图合成。

以黑色不透明 10 位画布上的白色 8 位图层为例。10 位 Alpha 的值为 3 时，原版先将其右移 2 位得到 0，再把整个图层扩展到 10 位，最终输出为 0。`SourceOver` 直接使用 10 位覆盖度，最终输出为 3。跨位深对照验证了 8 位上层与 10 或 12 位画布的组合。另测 8 组 10 位图层升到 12 位画布的组合，原版均返回“不支持颜色转换”。这 8 组单独记录，未计入下表。

## 对照与回归

[双向结果](overlay.csv)逐文件记录写入端、采样、位深、Alpha、尺寸、引用结构和像素核对结果。宽通道列留空表示该组只测 RGB8。

| 写入端 | 文件数 | 检查内容 |
| --- | ---: | --- |
| Rust | 120 | 裁边、交换上下层、画布外、极端偏移、重复 ID、异位深、透明与预乘、画布有序变换 |
| libheif 1.23.7 | 24 | 子图旋转与不透明 Grid 输入，含通用品牌的 AV1 文件 |

两端共检查 384 次放置，144 份结构与 RGB8、104 份高位深小端 RGB 全部一致。Rust 的 1 线程、4 线程和自动识别入口均参加对照。28 份文件的 Alpha 位深与对应颜色图不同，24 份混用颜色位深，两者交集为 16 份，6 份使用 Grid 输入。`SourceOver` 另用独立的浮点公式做单元测试。偏移解析覆盖全部 65536 组短字段取值以及 65551 组长字段边界和分布样本。

另从 4 份官方 AVIF 网格与 15 张 iPhone HEIC 各取 4 个位置的压缩图块，重封装为 19 份叠加图。只取 8 位 4:2:0 不透明输入，每份放置 5 次，核对了 76 个图块位置的压缩数据、描述符和 RGB8。原图本身是 Grid，不能据此推断手机会直接生成 `iovl`。实拍文件只在本地处理，未计入上述 144 份合成对照。原始文件另按[官方样本](avif-official.csv)和[网格原生平面](grid-native.zh-CN.md)口径回归。本批只评估兼容性。

按[网格对照环境](grid-derived.zh-CN.md)准备固定版本依赖后，在仓库根目录运行以下命令。

```sh
bash benchmarks/grid/build.sh
python3 benchmarks/grid/overlay.py --output target/alpha-oracle/overlay.csv
cmp target/alpha-oracle/overlay.csv docs/overlay.csv
cargo test --workspace --all-features overlay
```

## 范围

一个画布限同一编解码器的 1–5 次放置，包括重复引用。单幅上限 142606336 像素，按引用展开后的累计上限 570425344 像素，重复放置重复计费。解码可读带独立 Alpha 的编码图，也可读[不透明 Grid 和 iden](grid-derived.zh-CN.md)。[多层接口 mux_overlay_graph](direction-derived.zh-CN.md) 可写入至多 3 层叠加图，可放置规范的独立编码图，或通过 [OverlayItem::Derived](auxiliary-graphs.zh-CN.md) 放置不透明 Grid 和 iden。需要混合不同原色时可选用 `compose_linear`。[120 份嵌套对照](overlay-nested.csv)中，72 份 Rust 输出直接通过，48 份原版输出需在测试副本中替换不适用的 `miaf` 品牌才能继续验证。暂不接受带辅助图的 Grid 或 iden 输入、在 Grid 内放置叠加图或任意文件的原位修改。
