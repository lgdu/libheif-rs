# P7 第四批 · 混排、集合编辑与深度图

> 本文透明图性能表保留当时计入输出的总堆峰值。当前[工作峰值口径](working-memory.zh-CN.md)和[透明图全量结果](alpha-full.zh-CN.md)另列。集合与接口的功能验证不受影响。

现在可以在同一个 HEIC 或 AVIF 文件里混用位深、采样和颜色布局。可以打开本库生成的标准集合，直接改主图、缩略图和辅助图的关系。写回时重建容器，已有图像的压缩数据保持原样。原版对照版本为 libheif 1.23.7，所有测试均使用合成数据。

## 在已有集合中追加深度图

下面的 AVIF 示例以当前主图为父图，追加一张现成的单色深度图。若已有深度图则替换它，ID 保持不变。HEIC 使用相同的容器 API，解码时换用 `heif_heic`。

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use heif_core::{ImageCollection, ImageIndex};
    let album = std::fs::read("album.avif")?;
    let depth = std::fs::read("depth.avif")?;
    let index = ImageIndex::parse(&album)?;
    let master = index.primary_id();
    let mut edit = ImageCollection::from_file(&album)?;
    if let Some(id) = index.depth_image_id(master)? {
        edit.replace(id, &depth)?;
    } else {
        let id = edit.append(&depth)?;
        edit.set_depth(id, master)?;
    }
    let file = edit.write()?;
    let plane = heif_avif::decode_depth(&file, master)?;
    println!("Depth {} × {}", plane.width, plane.height);
    std::fs::write("album-depth.avif", file)?;
    Ok(())
}
```

## 哪些文件可以编辑

| 操作 | 约束与行为 |
| --- | --- |
| 从单图组合 | `mux_images` 一次封装，`ImageCollection::new` 建立可编辑集合。输入为本库规范单图，均为 AV1 或均为 HEVC。允许 RGB8 隐式 4:2:0、无损 GBR 和全范围 NCLX 1/13/6 的 8/10/12 位单色、4:2:0、4:2:2、4:4:4 混排 |
| 重新打开 | `from_file` 借用原文件，要求 `ftyp/meta/mdat` 顺序、连续编号、每图单个连续数据区间、限定的属性顺序，且每条引用只有一个目标。通用文件可先用 `ImageIndex` 查询。能索引的文件未必能编辑 |
| 主图和图片 | `set_primary` 接受顶层图片，写出时按它重新生成 `pitm` 和 `ftyp`。`append` 追加同编码单图，`replace` 替换图像及其全部属性，保留 ID 和关联。若替换破坏既有关联则拒绝操作，原状态继续有效 |
| 缩略图 | `set_thumbnail(child, master)` 按可见尺寸检查，宽和高均须小于父图。一个父图可带多张缩略图 |
| 透明度 | `set_alpha(child, master, premultiplied)` 要求单色，位深、编码尺寸与裁剪均匹配。预乘时写入从父图到 Alpha 的 `prem`。调用方须提供已符合标记的像素 |
| 深度 | `set_depth(child, master)` 可绑定不同尺寸和位深的单色深度图。可另用 [set_depth_representation 和 set_camera_intrinsics](sequence-depth.zh-CN.md) 写入标定 |
| 解绑与改绑 | `detach(child)` 将子图恢复为独立图片，移除相关引用，原单色辅助图恢复全范围 1/13/6。再次设置角色可直接改绑。写出按子图 ID 升序组织引用 |
| 数量与内存 | 至多 1,000 张图、1,000 条引用记录、100 个去重属性，文件上限 256 MiB。按类型和内容共享属性。编辑器保留 `pixi` 后、`auxC/clap` 前的非必需扩展，扩展按关联累计最多 256 MiB。未知必需属性会报错 |

每个子图在编辑器中只属于一个顶层父图。每个父图可同时有一张 Alpha 和一张深度图。文件主图不能作为子图。自引用、嵌套、重复角色、损坏的关联及不支持的项目和引用会被拒绝。压缩数据只在生成输出文件时复制，未解码校验码流。写回可能规范化属性编号和引用顺序。像素间距保留两个原始无符号整数，包括零值。若旧接口 `file_with_primary` 只改动了 `pitm`，导入时要求原品牌与某张顶层图片完全匹配，写回时根据当前主图重新选定品牌。

[编辑器](../crates/heif-core/src/pair/collection.rs)与[导入校验](../crates/heif-core/src/pair/collection/import.rs)共用几何、角色和资源限制。原版依据包括[主图品牌](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/brands.cc#L73-L140)、[辅助类型](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/context.cc#L880-L1025)和[引用上限](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/box.cc#L3939-L4009)。

## 按角色读取

- `ImageIndex::auxiliary_images(id)` 按原始引用顺序枚举。`alpha_image_id`、`depth_image_id` 和 `other_auxiliary_images` 分别查询透明度、深度和其余辅助图。`auxiliary_type(child)` 返回不含 NUL 的类型字符串字节。分类只读取属性，不加载压缩像素。
- `decode_item_rgba`、`decode_item_wide_rgba`、`decode_item_planar_with_alpha` 按指定父图 ID 解码。深度和自定义辅助图可以与 Alpha 共存。RGB 和普通平面接口遇到 Alpha 会报错。单独的深度图或自定义辅助图不影响不透明颜色输出。
- `decode_depth(data, master_id)` 只解码该父图关联的深度图，保留原生尺寸、位深及所有平面。读取支持现有原生解码器能处理的单色和多通道图片。没有深度图时返回错误。[P10.15](sequence-depth.zh-CN.md) 增加独立的 SEI 查询及标定后的逐点距离换算。
- 自定义辅助类型目前可读取和过滤。编辑器只接受规定的 Alpha 和深度类型。通用项目删除、共享子图写入、任意引用和属性编辑、实体组、mini、异位深 Alpha、自动预乘及反预乘仍待实现。

## 与原版交叉验证

| 样本 | 检验方法 | 结果 |
| --- | --- | --- |
| [混排集合](../tools/compatibility/alpha.rs) | 65×67，HEIC 和 AVIF，Q80 和无损。三组四图轮换全部 12 种原生格式为主图，另用三组双图核对 RGB8 和原生颜色属性 | 72 个文件与原版独立编码及封装的完整字节一致。240 个图像项的配置、原始数据、颜色和像素一致 |
| [多缩略图](../tools/compatibility/multi_image.rs) | 两种编码、两种质量。先让 ID 3 和 4 同属 ID 2，随后解除两条关系，把 ID 4 改绑到新主图 ID 1 | 两个状态共 8 个文件与原版逐字节一致 |
| [五图集合](../tools/compatibility/multi_image.c) | 129×97 颜色、64×64 缩略图、65×67 的 10 位深度、8 位 Alpha。两种编码各三种绑定状态，再各改写一份自定义类型 | 6 份标准和 2 份自定义样本由 Rust 生成，双方回读。核对四种过滤结果、缩略图、辅助平面、16 份 RGBA8 和 32 份 10 位大端或小端 RGBA。未声称原版能独立写出同样的深度集合 |
| 再次编辑 | 80 份已有 RGBA 样本、8 份多缩略图和上面的 6 份标准五图集合 | 94 份重新打开并写出后逐字节相同，属于上述与既有用例的复查。另对 2 份自定义辅助类型确认拒绝编辑 |
| [结构与错误边界](../crates/heif-core/tests/pair/relationships.rs) | 追加、替换、改绑、解绑、切换主图、未知属性及 UUID、截断和错误引用 | 验证编辑失败后状态不变、未替换的压缩数据完整、1,000 个图像和 1,000 条引用可往返 |

## 集合索引性能

[对照脚本](../benchmarks/libheif/index.py)只比较在内存中打开文件、读取主图 ID 和顶层 ID、逐图查询缩略图数量、Alpha 是否存在、深度和自定义辅助图数量，最后释放索引。两端都要返回预期的全部 ID 和关联数量。正常计时与堆跟踪分开运行，文件 I/O、样本生成、库初始化、调用方的固定输出数组和结果打印均排除。

原版使用 [C API](../benchmarks/libheif/index.cc) 的免复制读取和图像句柄。Rust 使用 [ImageIndex](../benchmarks/libheif/rust_index.rs) 按需解释属性。原版打开上下文时还会准备后续解码所需的数据，Rust 将部分工作推迟到实际取图。**这些数字只适用于列出集合内容，不计入四项编解码验收，也无法推断集合写入或像素解码速度。**

| 格式 | 文件 | 原版耗时 µs | Rust 耗时 µs | 加速 | 原版 → Rust 堆峰值 B | 降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| HEIC | 单图 | 10.801 / 10.725 | 0.298 / 0.295 | 36.20 / 36.34 | 6,896 → 64 | 99.07% |
| HEIC | 五图混排 | 32.008 / 21.282 | 0.984 / 0.831 | 32.51 / 25.61 | 18,748 → 192 | 98.98% |
| HEIC | 五图含关联 | 34.928 / 35.200 | 3.879 / 3.930 | 9.01 / 8.96 | 20,191 → 256 | 98.73% |
| HEIC | 千图集合 | 5643.736 / 5683.545 | 200.475 / 202.193 | 28.15 / 28.11 | 2,238,628 → 24,576 | 98.90% |
| AVIF | 单图 | 10.054 / 10.266 | 0.310 / 0.300 | 32.46 / 34.18 | 6,583 → 64 | 99.03% |
| AVIF | 五图混排 | 26.788 / 26.995 | 0.995 / 0.985 | 26.92 / 27.41 | 16,972 → 192 | 98.87% |
| AVIF | 五图含关联 | 32.595 / 30.958 | 3.937 / 3.767 | 8.28 / 8.22 | 18,483 → 256 | 98.61% |
| AVIF | 千图集合 | 5265.793 / 4743.918 | 196.655 / 231.251 | 26.78 / 20.51 | 2,222,331 → 24,576 | 98.89% |

斜线分隔两批数据，第二批反转样本顺序。每批 7 轮，轮流改变两端测量次序。每轮独立进程预热 2 次，计时循环 1,000 次，千图集合循环 10 次，单次耗时取各轮均值的中位数。另测每轮一次的堆峰值，取 7 轮最大值，两个批次的峰值相同。未计整个进程的 RSS、栈及编解码器内部内存。

两种格式的五图样本均含 128×96 的 4:2:0 和无损 GBR、64×64 缩略图、64×64 的 10 位单色深度和 128×96 的 8 位单色 Alpha。有引用时后三项挂接到 ID 2，主图仍为 ID 1。千图集合重复同一张 128×96 单图，主图为 ID 999。

实验环境为共享 Linux x86-64 主机，AMD EPYC 9V74，Rust 1.100.1、GCC 14.2。索引任务绑定逻辑 CPU 0，部分时段与其他核心上的编码任务并行。结果用于本轮回归，不能替代独占机器的正式验收。

## 透明图编解码复测

本次将辅助图索引的释放提前到原生解码之前。使用[透明图基准](../benchmarks/libheif/p7.py)重复常规组和 1080p 补测。计时逐次扣除原生编解码器及调用方耗时，内存取库自身活跃堆峰值。每个方向单线程、固定逻辑核，预热 2 次后测量 7 次，耗时取中位数，堆峰值取最大值。第二批反序跑相同样本。每项独立要求加速至少 2 倍且堆峰值下降至少 30%。详细样本和输入约束见[第二批实验](p7-alpha.zh-CN.md)。

常规组 **98/112**、1080p 组 **20/24** 同时达标。共 68 种组合，各测两批，按批次保留 **118/136** 项同时达标。当同一个组合的两批都必须通过时，结果为 **58/68**。48 项编码的完整文件字节、大小及颜色和 Alpha 重建指标均与原版一致。解码逐样本核对输出。下表每格为通过项数与总项数，最低值取两批和所有对应尺寸的最小值。

| 操作 | 输出或输入 | 常规双达标 | 1080p 双达标 | 耗时达标 | 堆峰值达标 | 最低加速 | 最低降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| HEIC 编码 | RGBA8 | 12/12 | 2/2 | 14/14 | 14/14 | 2.78× | 60.40% |
| HEIC 编码 | 高位深只读输入 | 8/8 | 2/2 | 10/10 | 10/10 | 3.17× | 43.50% |
| AVIF 编码 | RGBA8 | 12/12 | 2/2 | 14/14 | 14/14 | 3.49× | 59.82% |
| AVIF 编码 | 高位深只读输入 | 8/8 | 2/2 | 10/10 | 10/10 | 10.72× | 87.56% |
| HEIC 解码 | RGBA8 | 12/12 | 2/2 | 14/14 | 14/14 | 3.96× | 40.44% |
| HEIC 解码 | 高位深独立输出 | 2/8 | 0/2 | 2/10 | 4/10 | 1.17× | 0.89% |
| HEIC 解码 | 高位深复用输出 | 8/8 | 2/2 | 10/10 | 10/10 | 2.16× | 99.98% |
| HEIC 解码 | 高位深借用行 | 8/8 | 2/2 | 10/10 | 10/10 | 10.18× | 99.98% |
| AVIF 解码 | RGBA8 | 12/12 | 2/2 | 14/14 | 14/14 | 3.40× | 38.92% |
| AVIF 解码 | 高位深独立输出 | 0/8 | 0/2 | 3/10 | 0/10 | 1.32× | 0.27% |
| AVIF 解码 | 高位深复用输出 | 8/8 | 2/2 | 10/10 | 10/10 | 3.93× | 99.96% |
| AVIF 解码 | 高位深借用行 | 8/8 | 2/2 | 10/10 | 10/10 | 18.74× | 99.96% |

**有两种组合的耗时结论在两批之间变化。** HEIC 12 位 4:4:4 的 321×181 独立解码，Q80 两批分别为 2.95× 和 1.42×，无损分别为 2.13× 和 1.85×。Q80 第一批的 Rust 耗时 0.294 ms，高于第二批的 0.220 ms，但同批原版耗时也从 0.867 ms 变为 0.313 ms。不能把较高的倍数直接解释为 Rust 实际耗时更短。两种组合均需在独占机器上复核。

**独立输出有明确的内存下限。** 10 位和 12 位平面使用 16 位字。20 项高位深独立解码的堆峰值现在都等于最终返回的两份像素数据，比上批减少了索引占用的 192 B。另 28 项 RGBA8 解码也都减少 192 B。借用和复用解码的库自身堆峰值仍为 192 B。10 位 4:2:0 的 640×360 和 1920×1080 分别需要 1,152,000 B 和 10,368,000 B。12 位 4:4:4 的 321×181 需要 464,808 B。16 项仅输出就超过原版峰值的 70%。继续减少临时分配无法让这 16 项按当前返回格式达标。

复用接口要求调用方持有两份缓冲。单列库自身开销时，复用路径有 20/20 项达标。额外计入常驻容量和逐次分配、首次写入的准备耗时后，双目标通过 2/20 项。借用行只在回调期间有效。两种接口均单独统计，不能替代独立输出验收。

常规组对应 [f0a0a52](https://github.com/lgdu/libheif-rs/commit/f0a0a528ad2e9843ef4b9406cf122e98ef9547c9)，1080p 和集合索引对应 [c02ce18](https://github.com/lgdu/libheif-rs/commit/c02ce18afdd1277d4f416f99fd605efb5f144a9c)。后者仅新增索引基准。两组共用同一套编解码程序。真实照片按本地素材策略另行复测。

## 如何复测

在仓库根目录按[环境准备](benchmarks.zh-CN.md)安装依赖。索引基准和透明图基准应分别运行。CPU 编号换成运行机允许的逻辑核。

```sh
benchmarks/libheif/build.sh
cargo test --locked -p heif-core --test pair --test items
cargo test --locked --release -p heif-avif -p heif-heic --features encode --test multi_image --test alpha -- --include-ignored
cargo build --release --locked -p heif-avif -p heif-heic --features bench,encode --examples
python3 benchmarks/libheif/index.py --cpu 0 --output target/index-results
python3 benchmarks/libheif/p7.py --cpus 1,2,3,4 --output target/alpha-results
python3 benchmarks/libheif/p7.py --hd --cpus 1,2,3,4 --output target/alpha-hd-results
```
