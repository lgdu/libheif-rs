# P10.17 · HEIC 和 AVIF 注释与逐样本附加信息

[40 份双向互读结果](annotations.csv)覆盖 24 张静图和 16 段动画。Rust 写入 18 份，libheif 1.23.7 写入 22 份。每份均由两端读回，分别与预先定义的字段值和无损输入像素比较。

| 信息 | Rust 入口 | 文件中的位置 |
| --- | --- | --- |
| 图像注释 | `ImageIndex::text_item_ids`、`text_item`、`AnnotationWriter::add_text` | 隐藏 `mime` 项通过 `text` 引用指向一个或多个图像，`elng` 记录语言 |
| TAI | `ItemMetadata`、`TrackMetadata::clocks`、`SampleMetadata::timestamp` | `taic` 描述时钟，`itai` 是静图时间戳，`stai` 是逐样本时间戳 |
| GIMI | `content_id`、`ItemMetadata::component_ids` | 图像和组件各有一种 UUID 属性，轨道使用 `trak/meta` 内的 URI 项，样本使用 `suid` |
| OMAF | `ItemMetadata::projection` | `prfr` 记录投影，平面图省略此属性 |
| 逐样本数据 | `SequenceTrack::auxiliary_types`、`SequenceMovie::track_metadata`、`SequenceMuxer::set_track_metadata` | `saiz` 记录长度，`saio` 记录偏移，内容在本地 `mdat` |

## 给静图添加一条文字并保留已有属性

```rust
use heif_core::{AnnotationWriter, ImageIndex, ItemError, OmafProjection, TextItem};

fn annotate(file: &[u8]) -> Result<Vec<u8>, ItemError> {
    let index = ImageIndex::parse(file)?;
    let image = index.primary_id();
    let mut properties = index.item_metadata(image)?;
    properties.projection = OmafProjection::Equirectangular;
    let mut writer = AnnotationWriter::new(file)?;
    writer.set_item_metadata(image, &properties)?;
    let id = writer.add_text(&[image], &TextItem {
        content_type: "text/plain".into(),
        language: Some("zh-Hans".into()),
        text: "山顶全景".into(),
    })?;
    let bytes = writer.write()?;
    let result = ImageIndex::parse(&bytes)?;
    assert!(result.text_item_ids(image).any(|n| n == id));
    assert_eq!(result.text_item(id)?.text, "山顶全景");
    Ok(bytes)
}
```

`AnnotationWriter` 与 `RegionWriter` 是同一封装器，保留图像 ID 和压缩数据。`set_item_metadata` 整组替换该图的 TAI、GIMI 和投影属性。要修改其中一项，先读回原值再修改。其他图的引用、无关的 UUID 及区域注释继续保留。

- 处理自包含静图和动画封面的本地 `mdat` 和 `idat`。写入使用 16 位项 ID，沿用 1,000 项、100 个属性及 256 MiB 文件上限。[P10.25](annotation-updates.zh-CN.md) 可重定位已有非分片动画，不修改受保护的项。
- 文本写入要求非空、无内嵌 NUL 的 UTF-8。可选 `compression` 特性支持 Deflate、zlib 和 Brotli。语言标签可省略，不校验完整 BCP 47 语法。不会把普通 Exif 或 XMP 项自动当作图注。
- `OmafProjection` 区分平面、等距柱状和立方体投影。原版在编码前设置投影时，实测 `prfr` 非必需。在编码后的句柄上设置时，该属性带必需标志。两种已知投影都能读取原生栅格，不进行全景渲染。2 到 31 的保留值可读写，标为必需时拒绝解码。
- 组件 ID 最多 256 个，空字符串保留未赋值的序号。ID 按 UTF-8 透传，不检查外部标识符注册情况。

## 为已加入封装器的一条轨道写附加信息

```rust
use heif_core::{AuxiliaryOptions, ItemError, SampleMetadata, SequenceMuxer,
                TaiClockInfo, TaiTimestamp, TrackMetadata};

fn tag_track(mux: &mut SequenceMuxer, id: u32, times: &[u64]) -> Result<(), ItemError> {
    let samples = times.iter().map(|&tai_timestamp| SampleMetadata {
        timestamp: Some(TaiTimestamp {
            tai_timestamp,
            synchronization_state: true,
            ..Default::default()
        }),
        content_id: None,
    }).collect();
    let info = TrackMetadata {
        content_id: Some("camera-a".into()),
        clocks: vec![Some(TaiClockInfo {
            clock_type: 2, clock_resolution: 1000,
            time_uncertainty: 50, clock_drift_rate: -17,
        })],
        samples,
        ..Default::default()
    };
    mux.set_track_metadata(id, &info, AuxiliaryOptions {
        interleaved: true, require_timestamps: true, ..Default::default()
    })
}
```

示例假定轨道只有一个样本描述。先调用 `finish_into` 或 `add_uri_track` 取得轨道 ID，配置后再调用 `mux.finish()`。读取时将 `movie.track_metadata(id)?.samples[i]` 与 `movie.samples(id)?[i]` 配对。`i` 为从零开始的**物理样本序号**，遇到 B 帧、倒放、剪辑或循环时，使用帧的 `sample_index` 找回原始样本。时钟按 `description_index - 1` 选择，允许不同描述使用不同的时钟或不声明时钟。TAI 的单位为自 1958 年元旦起的纳秒，保留同步、生成失败、修改三个状态位，不影响 DTS、PTS 或帧时长。

独立的 `meta/urim` 轨有自己的时基和媒体样本，能通过 `cdsc` 描述视觉轨。两条轨各自都能附加 `stai` 和 `suid`。轨道 GIMI 标识使用 `urn:uuid:15beb8e4-944d-5fc6-a3dd-cb5a7e655c73`，与 URI 媒体样本内容分开。

- 默认连续写入。`interleaved` 开启后，每块一个媒体样本，附加数据紧邻对应样本之前，封装器同步更新受影响的所有轨道偏移。读取时支持每条流一个偏移或每块一个偏移，以及 `saio` 版本 0 和 1。只支持自包含、非分片序列。
- `samples` 为空表示不提供标准字段。非空时与物理样本等长。`None` 表示缺失。可分别要求所有样本提供时间戳或 ID。短 `saiz` 尾部按缺失处理。原版原始样本的 ID 接口将缺失与空串都读成空串，对照按非空 ID 计数。
- 每条流的单个载荷最多 255 字节，`suid` 的 UTF-8 内容最多 254 字节，另含一个结束字节。`AuxiliaryStream` 保留其他类型和参数的原始字节，不解释其语义。每轨最多 32 条附加流、400 万个流与样本组合、256 MiB 附加数据。拒绝未配对的表、重复类型与参数、非法长度、越界和不完整的字符串。

## 与原版对照

| 对照 | 文件 | 核对内容 |
| --- | ---: | --- |
| 静图常规写入 | 16 | 两种格式、两端写入，平面、等距柱状、立方体和保留值 31 |
| 原版句柄设置投影 | 4 | 两种已知投影，另在编码前设置图像时间戳 |
| GIMI 组件 | 4 | 两端写入，逐个核对 `Y`、空位、`Cr` |
| 视觉轨与 URI 轨 | 16 | 两种格式、两端写入、完整或稀疏字段、请求连续或交错布局 |

24 张静图共 48 条中英文注释。16 段动画含 32 条轨道和 128 个物理样本，核对 96 个样本时间戳、96 个非空样本 ID、16 条 `cdsc` 引用、原始数据和时长。另核对 24 张静图与 64 帧动画的原生 YUV。原版解码后的视觉帧也与原始样本的时间戳和 ID 对照。

[原版接口说明](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_sequences.h#L347-L360)注明交错开关被忽略。原版请求交错的 4 份文件实测仍为连续布局。Rust 请求交错的 4 份文件均验证了各样本的偏移和相邻关系，原版能读取全部样本。CSV 分列记录请求和实际布局。

[公开 HEIC](heic-public.zh-CN.md) 106 份与[官方 AVIF](avif-sequence.zh-CN.md) 251 条路径另计。12 张结果表与 P10.16 逐字节相同。101 份 HEIC 静图的 202 项输出一致，另有 5 份控制输入。AVIF 主图 247 份一致、1 份仅 Rust 可读、3 份双方拒读。专项元数据覆盖来自上述合成文件，公开回归用于检查已有行为。自定义流、短固定长度表、64 位偏移、重排和跨描述时钟由 [Rust 容器测试](../crates/heif-core/tests/sequence_writer.rs)覆盖。

## 复跑

Linux x86-64，libheif 1.23.7。两端使用无损设置，常规对照走相同的原生编解码器。另仅将 Rust 端的 HEVC 解码器切换至 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，40 行结果逐字节相同。原版常规构建关闭 `WITH_UNCOMPRESSED_CODEC` 时，组件 ID 接口无法返回值。以下命令用同版源码另建一份开启组件支持的库。运行前按[构建说明](../README.md)准备依赖。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/annotations.py --check

base="$PWD/target/libheif-bench"
extra="$PWD/target/annotation-components"
cmake -S "$base/libheif-1.23.7" -B "$extra/build" \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$extra/install" \
  -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_TESTING=OFF -DWITH_EXAMPLES=OFF \
  -DENABLE_PLUGIN_LOADING=OFF -DWITH_UNCOMPRESSED_CODEC=ON \
  -DWITH_AOM_ENCODER=ON -DWITH_AOM_DECODER=OFF -DWITH_DAV1D=ON \
  -DWITH_LIBDE265=ON -DWITH_X265=ON -DWITH_GDK_PIXBUF=OFF
cmake --build "$extra/build" --parallel 2
cmake --install "$extra/build"
HEIF_PREFIX="$extra/install" SEQUENCE_WORK="$extra/bin" bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/annotations.py --components "$extra/bin" --check
```

第一条 Python 命令只验常规 36 份，最后一条验全部 40 份。文件在临时目录生成，结果写入 `target/sequence-interop/annotations.csv`。仅提供 Rust 接口，兼容 C ABI 仍在 P12 跟踪。
