# P10.15 与 P10.24 · 多张可见静图、动画和深度标定

[动态标定、外参与坐标换算](sequence-calibration.zh-CN.md)补充按时间和按帧查询、投影、非均匀视差和分项对照结果。

**144 份 HEIC / AVIF 在 Rust 与 libheif 1.23.7 之间双向互读。** 每份保留 3 张可见静图、2 张深度图和 6 帧动画。两端读回的原生像素、深度归属、内参和帧时长一致。原版能读取四种深度表示的基本字段，未返回非线性视差曲线。动画标定采用项目定义的 URI 元数据，原版可读取原始载荷。

[逐文件结果](sequence-depth.csv) · [公开深度样本](sequence-depth-public.csv) · [兼容性矩阵](compatibility.zh-CN.md) · [路线图](roadmap.zh-CN.md)

## 选择图片与解码距离

```rust
use heif_core::{ImageIndex, SequenceMovie};

fn inspect(file: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let images = ImageIndex::parse(file)?;
    let master = images.primary_id();
    for item in images.top_level_images() {
        let image = heif_avif::decode_item_planar(file, item.id)?;
        println!("{} {}×{}", item.id, image.width, image.height);
    }
    if let Some(rep) = images.depth_representation(master)? {
        let depth = heif_avif::decode_depth(file, master)?;
        // 本例约定使用全范围的均匀 Z 或逆 Z，视差图另需立体参数。
        let z = depth.depth_distance_at(0, 0, &rep, None)?;
        println!("Z = {z}");
    }

    let movie = SequenceMovie::parse(file)?;
    let decoder = heif_avif::SequenceDecoder::new(file)?;
    if let Some(track) = decoder.track().depth_track() {
        let cal = movie.depth_calibration(track.id)?;
        println!("depth track {} calibrated = {}", track.id, cal.is_some());
    }
    Ok(())
}
```

HEIC 把 `heif_avif` 换成 `heif_heic`。以上示例枚举无 Alpha 的彩色静图。透明项可用 `decode_item_planar_with_alpha`。静图和轨道使用独立的 ID 空间，不能用主图编号选轨。`depth_representation(master_id)` 从父图沿 `auxl` 查找深度图，`camera_intrinsics(item_id)` 查询指定项自身的内参。没有深度图或没有表示参数时前者返回 `Ok(None)`，格式错误单独报错。`decode_depth` 仍可独立读取未标定的原始平面。

### 封装

```rust
use heif_core::{DepthCalibration, ImageCollection, SequenceMuxer, VisualHandler};
use heif_avif::{PlanarImage, SequenceEncoder};

fn write_album(
    stills: [&[u8]; 4],       // 三张可见图和一张单色深度图
    still_cal: &DepthCalibration,
    frames: &[(PlanarImage, PlanarImage, u32)],
    movie_cal: &DepthCalibration,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut album = ImageCollection::new(&stills, 2)?;
    album.set_depth(4, 2)?;
    album.set_depth_representation(4, Some(&still_cal.representation))?;
    album.set_camera_intrinsics(4, still_cal.intrinsics.as_ref())?;
    let mut encoder = SequenceEncoder::new(Default::default())?;
    encoder.set_encoded_cover(&album.write()?)?;
    for (image, depth, ticks) in frames {
        encoder.push_frame_with_depth(image, None, Some(depth), *ticks)?;
    }
    let mut movie = SequenceMuxer::new(1000)?;
    let main = encoder.finish_into(&mut movie, VisualHandler::Picture)?;
    // 本组没有 Alpha。若同时写入 Alpha，深度轨紧跟在 Alpha 轨之后。
    movie.add_depth_calibration(main + 1, movie_cal)?;
    Ok(movie.finish()?)
}
```

先用本项目相同编码格式的单图生成 `ImageCollection`，在动画第一帧前提交整个集合。首组视觉轨可以附带一个静图集合。封装器检查所有项目和引用，迁移 `iloc` 的本地偏移，保留 `pitm`、项目编号、缩略图、Alpha、预乘标记及深度关系。深度图、静图、动画可以使用不同的位深。多图集合限[可编辑布局](p7-relationships.zh-CN.md)，最多 1,000 项、100 个去重属性、256 MiB。单独的 Grid、iden、iovl 封面仍走原有路径。未支持在同一个多图集合中任意混排派生图或外部媒体。

## 标定与距离的边界

- 静图使用 `auxC` 深度 URN 后的长度前缀 SEI，载荷类型 177。读写近远裁面、最小和最大视差、视图编号和非线性模型。端点是否存在由独立标志决定。写入保留至多 32 位尾数。读回支持多个 NAL，拒绝重复标定、截断、保留指数、过长模型和冲突字段。重绑、解绑或替换深度项时清除旧表示。用 `ImageCollection::from_file` 重新打开原集合可保留标定。
- `cmin` 支持简单和完整内参，`pixel_matrix(width, height)` 返回行优先的 3×3 矩阵。焦距和主点由原始尺寸还原，简单内参的两个焦距以像素计相同。`range` 计算给定像素到相机光心的直线距离。坐标在裁剪、旋转和镜像之前。对已变换的像素可用 `ImageIndex::camera_projection` 还原坐标，`camera_extrinsics` 读取 `cmex` v0。畸变修正和跨相机自动配准待实现。
- `DepthRepresentation::distance` 返回光轴方向的 Z，`PlanarImage::depth_distance_at` 从第一平面读取一个原生样本，不生成整张浮点图。以下换算假设全范围码值，`t = code / (2^bits − 1)`。源文件采用其他量化或反向约定时需要先转换。**结果沿用源参数的单位**，不能仅按位深推断米数。

| 表示 | 轴向 Z 的计算 | 条件 |
|---|---|---|
| 均匀 Z | `distance` 保留 `(1−t) × near + t × far`。`distance_h265` 使用表 G.3 的 `(1−t) × far + t × near` | `0 < near < far` |
| 均匀逆 Z | `1 / ((1−t)/far + t/near)` | 同上，码值越大越近 |
| 均匀视差 | `fx × baseline / ((1−t) × d_min + t × d_max − d∞)` | 已校正的立体对。焦距、视差以像素计，基线决定长度单位，分母必须为正 |
| 非均匀视差 | 先按 H.265 G-10 将码值映射为均匀视差，再代入上一行 | 1 至 63 个内部偏移，横坐标严格递增 |

<a id="calibration-v1"></a>
### 动画固定标定的传递约定

原版的 `auxi` 只读辅助轨类型，公开 API 不能直接建立 `auxv` 深度轨。Rust 用标准 `meta/urim` 写入一个固定标定样本，通过唯一的 `cdsc` 指向深度轨。**载荷解释是本项目的扩展**。URI 是标识符，读取时不会联网。

- URI 为 `https://github.com/lgdu/libheif-rs/blob/main/docs/sequence-depth.zh-CN.md#calibration-v1`。
- 样本由一个完整 `auxC` 盒和可选的 `cmin` 盒组成。前者使用 `urn:mpeg:mpegB:cicp:systems:auxiliary:depth` 和上面的 SEI。`DepthCalibration::to_sample`、`from_sample` 负责序列化。
- 单个样本从时间零覆盖整个剪辑后的轨道，写入时使用电影时基，时长须能用正的 32 位刻度表示。v1 仅支持有限时长和固定参数。读取时检查轨道类型、目标、样本数、时长和重复标定。未匹配该 URI 的其他元数据不会自动视为标定。
- libheif 核对 URI、关联方向、时钟和样本字节。距离换算由 Rust 和独立公式验证。其他读取器需要实现此约定才能自动解释动画标定。

<a id="calibration-v2"></a>
### 动画动态标定的传递约定

- URI 为 `https://github.com/lgdu/libheif-rs/blob/main/docs/sequence-depth.zh-CN.md#calibration-v2`。仍使用单一 `meta/urim` 和一条 `cdsc` 指向深度轨。该 URI 和 v1 互斥。
- 每个样本按顺序包含必需的 `auxC`、可选的 `cmin` 和可选的 `cmex` v0，省略参数表示该项缺失。连续正时长的完整快照从零开始，按编辑后的电影时间覆盖目标轨，允许独立时基。没有独立的编辑列表或合成偏移表。
- 通过 `SequenceMuxer::add_depth_calibration_track` 写入，通过 `SequenceMovie::depth_calibration_timeline` 读取两个版本。具体边界和示例见 [P10.24](sequence-calibration.zh-CN.md)。

## 验证结果

| 写入方 | 文件 | 可见静图 | 静态深度图 | 动画帧 | 动画深度帧 | Rust 定位 |
|---|---:|---:|---:|---:|---:|---:|
| Rust | 72 | 216 | 144 | 432 | 432 | 1,728 |
| libheif | 72 | 216 | 144 | 432 | 0 | 1,728 |
| 合计 | 144 | 432 | 288 | 864 | 432 | 3,456 |

- 两种格式各测 8、10、12 位。静图 ID 1、2、3 轮流作为主图，尺寸为 64×64、128×64、64×64。ID 4 和 5 分别标定第一张和第三张。第二张没有深度。动画 64×64，帧时长按 40、20、30 ms 重复两次。两端各用 1、4 线程读动画，每次按帧号与末刻度定位。静图按 ID 解码。与无损源逐字节比较，计数不重复累计线程和读取端。
- 原版写入端使用公开 `heif_item_add_raw_property` 和 `heif_context_add_item_reference`。Python 独立构造标定字节，不用 Rust 封装结果作为原版写入输入。原版直接写出动画颜色轨。深度动画轨只由 Rust 写入，原版逐帧读取，并提取 72 份原始标定载荷。
- 两端核对 288 份静图标定字段及内参。其中 72 个非线性模型在原版的 `depth_nonlinear_representation_model_size` 为 0，Rust 保留值 `[1,3,7]`。上游 [SEI 读取实现](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/codecs/hevc_boxes.cc#L566) 尚未解析曲线。
- [独立计算](../benchmarks/sequence/album.py)按源数据重新计算 2,880 个点的 Z 和直线距离，相对误差不超过 `10⁻¹²`。每个可换算的平面测左上角、主点、右下角和非对称位置，其中非均匀视差的 720 个点从 P10.24 开始纳入。测试使用近远端 0.5 和 16，或视差范围 −2 到 30、无穷远视差 −4、焦距 48、基线 0.125。这些合成值仅用于验证数学与封装。
- [公开深度图](sequence-depth-public.csv)逐字节核对 HEIC `depth-map.heic` 的 1,200×900 平面和 AVIF `colors-animated-8bpc-depth-exif-xmp.avif` 的 5 帧 150×150 平面，共 1,192,500 个 8 位深度值。两者均无本次支持的距离标定。公开样本无法验证场景的真实物理距离。
- 重跑 [106 份 HEIC](heic-public.zh-CN.md) 与 [251 条 AVIF 路径](avif-sequence.zh-CN.md)，12 张结果表和 P10.23 逐字节一致。HEIC 含 101 份静图的 202 个一致输出，另有 5 份控制输入。AVIF 主图 247 条一致，1 条仅 Rust 可读，3 条双方拒读。

## 复跑

Linux x86-64，libheif 1.23.7、libde265 1.1.3、dav1d 1.5.1、libaom 3.12.1、x265 4.1。P10.15 另将 Rust 端 HEVC 解码器替换成 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，专项和公开深度结果相同。`HEIC_DATA`、`AVIF_DATA` 分别指向以来源名和仓库名为第一级子目录的本地样本目录。省略两个目录参数只测合成输入。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/album.py --check --heic-data "$HEIC_DATA" --avif-data "$AVIF_DATA"
cargo test --locked -p heif-core --test depth --test pair --test sequence_writer
```
