# P10.25 · 蒙版、压缩文本与已有动画注释

[104 份专项结果](annotation-updates.csv)与[12 份公开动画的编辑结果](annotation-public.csv)分别记录。对照版本为 Linux x86-64 上的 libheif 1.23.7。公开动画取自本轮 357 份回归输入，统计单位是仓库路径。没有把这些路径重复计入文件总数。

| 场景 | 覆盖 | 验证结果 |
| --- | ---: | --- |
| 引用蒙版 | 60 份，344,064 个采样值 | 48 份与原版蒙版接口一致。12 份灰色叠加图由原版解码出 RGB，三个平面与预期值分别一致 |
| Deflate 内联蒙版 | 4 份，16,764 个像素 | Rust 逐像素一致，Python zlib 独立解压一致。原版打开文件后返回零个区域 |
| 文本 | 16 份，双向写入 | 启用压缩的原版全部一致。常规构建读回 4 份原文，12 份报告不支持压缩 |
| 已有合成动画 | 24 份，192 个物理样本 | 原版及 Rust 均读回新注释。媒体数据、轨道引用、时间和 96 帧无损 YUV 一致 |
| 已有公开动画 | 12 份，19 条轨道，460 个物理样本 | Rust 逐样本一致。原版在 11 份上读回新 GIMI，另 1 份缺 `pitm`，改写前后均拒读 |

## 选择接口

- `heif-core` 默认不引入压缩依赖，`add_regions` 和 `add_text` 仍写原文。需要压缩时启用 `heif-core` 的 `compression` 特性。它使用 Rust 的 `miniz_oxide` 和 `brotli`。未启用时遇到压缩流会明确返回不支持。
- `RegionWriter` 与 `AnnotationWriter` 是同一类型。`add_encoded_mask` 导入另一文件主图及其依赖，返回隐藏的项目 ID。将 ID 放入 `Region::ReferencedMask`，再用 `add_regions` 关联图片。`replace_regions` 可修改已有区域组的几何、位图和有序引用，保留原有区域项 ID 以及绑定的图片。
- 只有轨道需要改动时，用 `SequenceMovie::rewrite_annotations`。同时修改封面和轨道时，用 `AnnotationWriter::write_with_track_metadata`。写入器返回新的文件字节，原文件不变。请按实际轨道 ID 传入完整的 `TrackMetadata`。只改个别字段时，先读后改，避免清掉未指定的值。

以下示例替换已有封面图注，更新主轨和首个物理样本的内容 ID。它假定动画带静态封面及现有文本项。`track(0)` 选出默认图像轨，写回时传该轨的真实 ID。

```rust
use heif_core::{AnnotationWriter, ImageIndex, SequenceMovie, TextCompression};

fn revise(file: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let index = ImageIndex::parse(file)?;
    let id = index.text_item_ids(index.primary_id()).next().ok_or("missing caption")?;
    let mut text = index.text_item_with_limit(id, 64 * 1024)?;
    text.text = "动画封面".into();
    text.language = Some("zh-Hans".into());

    let movie = SequenceMovie::parse(file)?;
    let track = movie.track(0).ok_or("missing picture track")?.id;
    let mut info = movie.track_metadata(track)?;
    info.content_id = Some("scene-2".into());
    info.samples.first_mut().ok_or("empty track")?.content_id = Some("first".into());

    let mut writer = AnnotationWriter::new(file)?;
    writer.replace_text(id, &text, TextCompression::Zlib)?;
    Ok(writer.write_with_track_metadata(&[(track, &info)])?)
}
```

## 编码和互读边界

**编码蒙版**　两种主图编码分别搭配 AV1、HEVC 蒙版，覆盖 8、10、12 位单色和五种结构。60 份中 30 份跨编码，48 份使用派生图，两者有交集。结构包括直接编码、旋转 `iden`、`grid`、旋转 `iden → grid` 和 `iovl`。导入保留编码载荷、属性与变换，重排项目编号及 `dimg` 依赖，不复制无关图片。`heif_sequence::decode_region_mask` 按蒙版本身的编码分派，已知编码时也可直接调用相应的解码库。原版 `heif_region_get_mask_image` 在 12 份 `iovl` 上返回颜色转换错误，测试另读引用图的原生 RGB。仅当三个通道相同才提取为灰度，不推测彩色叠加图的转换规则。导入的单个派生图要求编码统一、无附属图。

**内联蒙版**　`add_regions_with_compression` 选择 `MaskCompression::Deflate`，按 ISO/IEC 23008-12 的内联蒙版方法 1 封装 RFC 1951 位流。几何字段取 16 或 32 位，压缩长度始终取 32 位大端。像素逐行连续、高位在前。`Region::InlineMask` 保存解压后的位图，长度严格等于 `ceil(width × height / 8)`。拒绝截断、多余数据和超限输出。测试刻意使用宽 127、高 33 的非字节对齐图案。原版 [region.cc](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/region.cc#L446-L452) 明确拒绝方法 1，[context.cc](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/context.cc#L1207-L1213) 未将该错误传到文件打开接口。需要兼容此版原生读者时，请使用未压缩内联蒙版。

**文本**　`add_text_with_compression` 和 `replace_text` 接受 `TextCompression::{None, Deflate, Zlib, Brotli}`，分别对应未压缩、`deflate`、`compress_zlib` 和 `br`。`ImageIndex::text_compression` 查询编码，`text_item_with_limit` 限制展开后的字节数。正文须为非空、无内嵌 NUL 的 UTF-8。替换时保留项目编号和原有 `text` 目标，更新或移除 `elng`。对照按两种格式、两个写入端、四种编码各写一份 24,000 字节的中英文正文。原版通过 MIME 项、`text` 引用及语言属性写入，两端核对原文与语言。`disabled` 表示常规基线缺相应压缩支持，`enabled-exact` 来自同版本补充构建。

**动画**　合成输入包括原版写入的 8 份、Rust 写入的 8 份无封面和 8 份带封面动画。覆盖稠密和稀疏的时间戳、内容 ID、连续或交错存储的附加信息。保留 URI 元数据轨，修改图像轨时钟、轨道和逐样本 GIMI 及 TAI 时间戳。封面用例先添加英文图注，再按原 ID 替换为 zlib 压缩的中文，并检查旧正文未残留。改写按物理样本顺序保留时长、同步点、样本描述切换、编辑列表及轨道引用。更新 `stco` 或 `co64`，用连续布局重建 `saiz` 和 `saio`，文件偏移与存放顺序可能改变。

**公开动画**　逐一检查 11 份 AVIF 和 1 份 HEIC。比较更新前后的样本字节、DTS、PTS、解码及显示时长、同步标志与描述索引。另核对 10 处封面项目与首样本的共享关系和 4 个轨道 Exif/XMP 项。原版对可见轨道按一轮物理数据比较载荷和时间，另读主轨及首样本的新标识。AAC 仅由 Rust 核对。libavif Android 测试目录的 Chimera 缺少主图项声明，保留原结构，仅改轨道。该路径与 av1-avif 仓库中的同名文件分列。

写入限自包含、非分片的已支持布局。未知偏移结构、外部资源、受保护的项目和音轨注释编辑不在支持范围内。沿用 256 MiB 文件上限、1,000 项、100 个属性、16 位项目编号和单幅蒙版 142,606,336 像素上限。以上均为 Rust API，C ABI 另计。

## 回归和复跑

[106 份公开 HEIC](heic-public.zh-CN.md) 中 101 份静图的 202 项输出与原版逐字节一致，另 5 份为控制输入。[251 份官方 AVIF](avif-sequence.zh-CN.md) 中主图 247 份一致、1 份仅 Rust 可读、3 份双方拒读。12 张结果表共 1,910 条记录和 8 项透明图检查与 P10.24 一致。另复跑 [228 份区域文件](regions.zh-CN.md)与 [40 份注释文件](annotations.zh-CN.md)。

先按[注释复跑说明](annotations.zh-CN.md#复跑)构建常规对照和 `target/annotation-components/bin`。补充构建需要 zlib 和 Brotli 开发包，开启 `WITH_UNCOMPRESSED_CODEC`，确认两种压缩库均被检测到。用上述公开回归说明准备本地样本目录，执行以下命令。

```sh
cargo test --locked -p heif-core --features compression --test pair --test sequence_writer
python3 benchmarks/sequence/updates.py --extra target/annotation-components/bin --check
python3 benchmarks/sequence/updates_public.py --check
```

公开验证支持 `--heic-data` 和 `--avif-data` 指定本地目录。脚本在临时目录写入新文件，结果表生成到 `target/sequence-interop`。`--check` 对比仓库中的 CSV。专项表的 `units` 按场景分别表示蒙版采样数、正文原始字节数或物理样本数。
