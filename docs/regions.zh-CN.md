# P10.16 · HEIC 和 AVIF 区域注释与蒙版

**228 份无损合成文件的原始几何、主图亮度和蒙版样本均与源数据一致。** 旋转 90° 或 270° 时，libheif 1.23.7 在横坐标计算中重复使用 x。Rust 默认遵循像素变换，另提供与该版本一致的坐标接口。原版有 6 份彩色蒙版无法直接转为单色，这些文件改用原生 Y 平面核对。

[逐文件对照](regions.csv) · [验证程序](../benchmarks/sequence/regions.py) · [兼容性矩阵](compatibility.zh-CN.md) · [后续计划](roadmap.zh-CN.md)

## 读取

`ImageIndex::region_item_ids` 沿 `rgan → cdsc → 图像` 枚举。指定图片可以有多组注释，同一组也可供多张图片使用。每组有自己的参考宽高。ID、计数和列表通过 Rust 值、迭代器和切片取得。

```rust
use heif_core::{ImageIndex, Region};

fn inspect(file: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let index = ImageIndex::parse(file)?;
    let id = index.primary_id();
    for key in index.region_item_ids(id) {
        let item = index.region_item(key)?;
        let t = index.region_transform(id, item.reference_size)?;
        for region in &item.regions {
            match region {
                Region::Point(p) => println!("{:?}", t.point(*p)),
                Region::Rectangle { origin, size } => {
                    println!("{:?} {:?}", t.point(*origin), t.extent(*size));
                }
                Region::Ellipse { center, radii } => {
                    let (rx, ry) = t.extent(*radii);
                    println!("{:?} {} {}", t.point(*center), rx.abs(), ry.abs());
                }
                Region::Polygon(points) | Region::Polyline(points) => {
                    for p in points { println!("{:?}", t.point(*p)); }
                }
                Region::InlineMask { .. } | Region::ReferencedMask { .. } => {
                    let m = heif_avif::decode_region_mask(file, region)?;
                    println!("{}×{} / {} bits", m.width, m.height, m.bits);
                }
            }
        }
    }
    Ok(())
}
```

HEIC 改用 `heif_heic::decode_region_mask`。如果只需内联或无压缩蒙版，可用 `index.region_mask(region)`，无需链接图像解码库。`index.mask_image(id)` 也能按 ID 读取 `mski`。

## 写入

```rust
use heif_core::{MaskImage, Region, RegionItem, RegionWriter};

fn annotate(still: &[u8]) -> Result<Vec<u8>, heif_core::ItemError> {
    let master = heif_core::ImageIndex::parse(still)?.primary_id();
    let mut writer = RegionWriter::new(still)?;
    let mask = MaskImage {
        width: 3, height: 2, bits: 8,
        bytes: vec![0, 90, 180, 127, 128, 255],
    };
    let binary = Region::inline_mask((12, 14), (3, 2), &mask)?;
    let id = writer.add_mask(mask)?;
    let group = RegionItem {
        reference_size: (640, 480),
        regions: vec![
            Region::Point((105, 36)),
            Region::Polygon(vec![(10, 12), (26, 15), (32, 22)]),
            binary,
            Region::ReferencedMask { origin: (32, 40), size: (0, 0), item_id: id },
        ],
    };
    writer.add_regions(&[master], &group)?;
    writer.write()
}
```

- 写入标准 `rgan` 版本 0。按整组范围选择 16 或 32 位字段，保留负坐标及大尺寸。每组写入 1–255 个区域，累计最多 1,048,576 个多边形或折线顶点。读取拒绝未知几何、无效点数、截断、蒙版引用数不匹配和非法长度。
- 内联位图按行顺序连续排列，最高位在前，仅末字节补齐。`Region::inline_mask` 使用 8 位输入的最高位，按声明尺寸从左上角裁剪或在右、下补零。展开值为 0 或 255。直接构造 `InlineMask` 需提供精确字节数。[P10.25](annotation-updates.zh-CN.md) 可用 `compression` 特性读写 Deflate。
- `mask` 引用按区域出现顺序解析，允许复用。宽或高为零时，各自继承引用图的 `ispe`。引用目标不再列为独立可见图片。`mski` 支持 8/16 位，16 位用小端样本，与本次 x86-64 的原版读回一致。编码图可引用同一文件中已有的非主图，支持同编码单色及 YCbCr 的原生 Y。`add_encoded_mask` 和 `heif_sequence::decode_region_mask` 支持跨编码和单一编码的派生蒙版。叠加图要求 RGB 三个通道相同。
- `MaskImage` 按自身的像素尺寸输出。区域原点、宽高决定放置范围，不会触发重采样或将主图的方向重复应用到蒙版上。
- 写入器处理自包含静图和动画封面，保留项目编号和已编码数据，重新建立本地数据偏移。上限为 1,000 个项目、100 个属性、256 MiB、16 位项目编号。支持再次打开追加或替换区域项，并重定位已有非分片动画的轨道数据。不支持外部引用、受保护项目或未知布局。

## 两套坐标

先按 `ispe` 和参考宽高分别缩放，再按属性关联顺序执行 `clap`、`irot`、`imir`。参考点可以位于图外。矩形的有向尺寸包含翻转后的符号，包围框需将起点和终点逐轴取最小值。

| 接口 | 四分之一圈下的横坐标 | 裁剪尺寸 |
|---|---|---|
| `region_transform` | `a·x + b·y + tx` | 有效像素交集 |
| `libheif_region_transform` | `a·x + b·x + tx` | 原版标称尺寸及未裁切的原点 |

举例，主图 64×64、参考尺寸 32×16，点 (7, 5) 对应像素 (14, 20)。逆时针 90° 后，像素位于 **(20, 49)**。[原版公式](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/region.cc#L620)得出 **(28, 49)**。两种模式的有向尺寸相同。专项对照使用图内整数裁剪。

## 原版对照与回归

| 文件来源 | 文件数 | 引用蒙版 | 原版读取方式 |
|---|---:|---|---|
| Rust 写入 | 72 | 8 位 mski | 蒙版接口 |
| libheif 写入 | 72 | 8 位 mski | 蒙版接口 |
| Rust 写入 | 72 | 16 位 mski | 蒙版接口，原版编码器只写 8 位 |
| Rust 写入 | 6 | 8/10/12 位单色 HEVC、AV1 | 蒙版接口 |
| Rust 写入 | 6 | 8/10/12 位 4:2:0 HEVC、AV1 | 蒙版接口报 3003，另解码原生 Y 平面 |

每份文件均由两端读取。前 216 份按 4 个旋转角度、3 个镜像选项和 3 组裁剪及执行顺序组合，含无操作时的等价路径。其余 12 份专测编码引用。每份还包含两张内联蒙版，一张直接提供位流，另一张从大于声明宽度且小于声明高度的图像生成。

- 合计 456 个区域项、2,052 个区域、684 张蒙版和 634,368 个主图 Y 样本。Python 逐行重排无损源，核对主图 Y、点坐标、有向尺寸、打包位流及完整蒙版平面。每份文件只计一次。
- 兼容模式 228 份与原版一致。默认模式 228 份与独立公式一致，其中 108 份与原版有横坐标差异。CSV 的 `pixel_x/y` 和 `libheif_x/y` 是首个点的示例，`mask_api` 明确记录原版取样路径。
- [容器测试](../crates/heif-core/tests/pair/regions.rs)对照上游 `tests/region.cc` 的 9 个主题，6 项移植，3 项部分移植。部分项涉及不同格式的无注释输入、C 指针与长度参数及错误子码。另测多个引用顺序、共享注释、重新封装、32 位坐标和非法载荷。
- 公开回归另计 [106 份 HEIC](heic-public.zh-CN.md) 和 [251 条 AVIF](avif-sequence.zh-CN.md)。完整重跑的 12 张结果表与 P10.15 逐字节一致。公开文件用于检查已有行为，区域专项依赖合成文件。

## 复跑

Linux x86-64，libheif 1.23.7，libde265 1.1.3，dav1d 1.5.1，x265 4.1，libaom 3.12.1。两端编码器使用无损设置。专项文件在临时目录中生成。另仅将 Rust 端 HEVC 解码器切换为 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，完整复跑后 228 行 CSV 逐字节一致。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/regions.py --check
cargo test --locked -p heif-core regions::
```
