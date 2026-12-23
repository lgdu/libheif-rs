# P7 第三批 · 写入多张独立图片

`heif_core::mux_images(files, primary_id)` 将本项目编码器生成的标准独立单图合成一个 HEIC 或 AVIF 集合。封装时直接使用已有压缩数据，不调用编解码器。输入顺序决定从 1 开始的图像 ID，主图可任选。主图的文件品牌会保留，包括 HEIC 奇数可见尺寸对 `miaf` 的影响。

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let first = std::fs::read("first.heic")?;
    let cover = std::fs::read("cover.heic")?;
    let last = std::fs::read("last.heic")?;
    let output = heif_core::mux_images(&[&first, &cover, &last], 2)?;
    let index = heif_core::ImageIndex::parse(&output)?;
    assert_eq!(index.primary_id(), 2);
    assert!(index.top_level_images().map(|item| item.id).eq(1..=3));
    let third = heif_heic::decode_item_planar(&output, 3)?;
    println!("{} × {}", third.width, third.height);
    std::fs::write("album.heic", output)?;
    Ok(())
}
```

## 支持范围

- RGB8 可以使用有损 4:2:0 或无损 GBR。原生平面可以使用 8、10 或 12 位单色、4:2:0、4:2:2 或 4:4:4，要求全范围 NCLX 1/13/6。各图的可见尺寸、裁剪窗口和实际数据可以不同。
- 本批对照使用相同布局。[第四批](p7-relationships.zh-CN.md)已允许同编码内不同采样、位深和颜色配置混排。每个输入均须符合本库单图封装结构。单图经校验后逐字节复制，双图 RGB8 继续支持 `mux_collection`。未知属性、已有集合、带 Alpha 或缩略图的文件会被拒绝，以免丢失语义。
- 最多 1,000 张图片，去重后最多 100 个属性，完整输出不超过 256 MiB。前两项分别对应原版的 [max_items 与 max_children_per_box](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/security_limits.cc#L38-L47)。[原版 iinf 使用图像项上限](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/box.cc#L1111-L1118)，ipco 使用子框上限。文件大小是本库的独立限制。
- [写入器](../crates/heif-core/src/pair/collection.rs)按属性类型和完整内容去重，按照首次出现的顺序写入属性表，分别重映射各图关联和必需标志。分配输出前检查文件头和所有数据段的总大小。压缩像素不做内容去重。
- 现有集合更换主图可用 `ImageIndex::file_with_primary`。该入口只在副本中改写 `pitm`，不会重新推导文件品牌。需要按目标主图确定品牌时，用原始单图调用 `mux_images`，或对规范集合使用 `ImageCollection::from_file`、`set_primary` 和 `write`。

## libheif 1.23.7 对照

| 对照 | 输入与主图 | 验证范围 |
| --- | --- | --- |
| [RGB8 三图、五图](../tools/compatibility/multi_image.rs) | 两种格式 × Q80 和无损 × 两种集合大小，主图分别为 ID 2 和 4 | 8 个完整文件逐字节一致，32 张图的 ID、主图标记、缩略图数量、RGB8 和原生像素一致 |
| [原生平面三图](../tools/compatibility/alpha.rs) | 两种格式 × 三种位深 × 四种采样 × Q80 和无损。每次使用三张内容不同的图片，主图为 ID 2 | 48 个完整文件逐字节一致。144 次按 ID 回读的原生输出和颜色信息均与原版相同，24 个无损集合的样本与输入一致 |
| [千图集合](../tools/compatibility/multi_image.c) | 两种格式，重复 64×64 无损单图，主图为 ID 999 | 原版枚举全部 1,000 个 ID，检查尺寸和主图，解码 ID 999。Rust 按主图与指定 ID 分别复核 |
| [数量与错误边界](../crates/heif-core/tests/pair/collection.rs) | 单图、双图、三图、重复图片和不同尺寸 | 验证 100/101 个属性、1,000/1,001 张图片、ID 256 和 1,000、文件头计入总量、非法主图及不兼容布局 |

另在本机使用三张循环排列的 Q80 合成单图，分别封装 1、2、3、5、32、100、255、256、257、512、999、1,000 张图片。24 份文件均由原版成功打开，核对所有 ID、尺寸及主图标记，解码首张、中间、末张和主图，与独立解码逐字节对照。Rust 按 ID 核对全部原始码流、配置和裁剪信息。这项边界检查只验证已有文件的回读。

在仓库根目录先按[基准说明](benchmarks.zh-CN.md)构建原版。自动化对照使用合成内容。

```sh
cargo test --locked -p heif-core --test pair
cargo test --locked --release -p heif-avif -p heif-heic --features encode --test multi_image --test alpha -- --include-ignored
```

多图封装的功能对照独立于[透明图性能验收](p7-alpha.zh-CN.md)。本批尚未测量集合改写的时间或峰值。[第四批](p7-relationships.zh-CN.md)覆盖混合布局、关联图片、受限编辑和非必需属性保留，另测索引查询的时间与堆峰值。
