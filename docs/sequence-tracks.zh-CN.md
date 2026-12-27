# P10.13　HEIC 和 AVIF 多轨读写

> [P14.1 分片读取](p141.zh-CN.md)　支持完整的自包含分片文件。使用 `sample_iter` 按解码顺序借用样本，普通单调表无需为每个样本保留索引。

**48 份 Rust 与 libheif 双向互读文件，加上 6 份 FFmpeg 双视频轨重封装，504 帧的原生 YUV 和帧时长全部一致。** 逐轨核对 144 个独立元数据样本、120 条引用和 2,016 次随机定位。FFmpeg 生成的非循环编辑列表在两端的重复计数字段有差异，实际都播放一轮。

[逐文件结果](sequence-tracks.csv) · [互读程序](../benchmarks/sequence/tracks.py) · [目录实现](../crates/heif-core/src/sequence/movie.rs) · [封装实现](../crates/heif-core/src/sequence/write/mux.rs) · [兼容性矩阵](compatibility.zh-CN.md)

## 选择轨道

`SequenceMovie::parse` 只读电影和轨道目录，无需编解码器。`tracks()` 按文件顺序枚举，保留真实 ID、启用标志、处理器类型、尺寸、两种时长、样本描述和引用。`track_duration` 按电影时基计数，`duration` 按该轨的媒体时基计数。`entry(1)` 取第一个样本描述，遇到描述切换应使用当前样本的 `description_index`。

```rust
let movie = heif_core::SequenceMovie::parse(&bytes)?;
for track in movie.tracks() {
    println!("{} {:?} {} Hz", track.id, track.handler, track.timescale);
    if &track.handler == b"meta" {
        for sample in movie.samples(track.id)? {
            let entry = track.entry(sample.description_index).unwrap();
            println!("{:?} {} {}", entry.uri, sample.dts, sample.bytes.len());
        }
        for target in track.targets(*b"cdsc") {
            println!("{} -> {}", track.id, target);
        }
    }
}
```

- `AvifTrack::parse`、`HeicTrack::parse` 和 `SequenceDecoder::new` 保留唯一主轨约束。多条主轨时调用 `parse_track(&bytes, id)` 或对应编解码库的 `SequenceDecoder::with_track(&bytes, id, threads, max_plays)`。只有显式传 0 才按文件顺序取第一条启用、非缩略图的 `pict` 或 `vide` 主轨。非零 ID 不存在时不会改选其他轨。
- 各组的 `auxl`、`prem` 与 `thmb` 按目标 ID 绑定。解码器仅装配所选主轨的辅助图，仍检查全局 ID 与关系。`references()` 返回类型和目标，`referring_tracks(target, kind)` 反查来源。普通引用允许同类型多个目标，也允许不同类型互相指向。拒绝重复边、自指、悬空和角色冲突。
- `movie.samples(id)` 按需建立物理索引，载荷借用输入，保留原始解码时间和显示时间。它不展开剪辑与循环。元数据按自身时钟读取，不按画面帧号强行配对。URI 只标识载荷类型，不访问网络。

## 写入视频和定时元数据

假定 `pictures` 和 `video` 是已分别送入帧的两个同编码 `SequenceEncoder`。已有压缩数据时也可用 `SequenceWriter::finish_into` 提供各轨的样本描述。

```rust
use heif_core::{MetadataSample, SequenceMuxer, VisualHandler};

let mut mux = SequenceMuxer::new(1000)?;
let a = pictures.finish_into(&mut mux, VisualHandler::Picture)?;
let b = video.finish_into(&mut mux, VisualHandler::Video)?;
let samples = [
    MetadataSample { duration: 80, bytes: b"a\x00b" },
    MetadataSample { duration: 160, bytes: b"\x00\xff\x01\x00" },
    MetadataSample { duration: 120, bytes: b"12345" },
];
let m = mux.add_uri_track("urn:example:heif:telemetry", 2000, &samples)?;
mux.add_reference(m, *b"cdsc", a)?;
mux.add_reference(m, *b"cdsc", b)?;
mux.add_reference(a, *b"xref", m)?;
let file = mux.finish()?;
```

每次 `finish_into` 返回的是主轨 ID，Alpha 和深度轨另占 ID。各组可以有不同的尺寸和媒体时基。带剪辑的轨道共用电影时基，只有首组可以提供静态封面或[同编码多静图集合](sequence-depth.zh-CN.md)。元数据须在首组之后添加，样本必须非空且时长为正。每轨长度换算成电影刻度时向上取整，最长轨决定 `mvhd`。例如 2,000 Hz 下 131 刻度的元数据，比 20 ms 的画面更长，电影时基为 1,000 Hz 时长度为 66 刻度。

## 互操作性验证

| 写入方 | 文件 | 视觉轨 | 帧 | 元数据样本 | 引用 | Rust 定位 |
|---|---:|---:|---:|---:|---:|---:|
| Rust | 24 | 36 | 216 | 72 | 60 | 864 |
| libheif 1.23.7 | 24 | 36 | 216 | 72 | 60 | 864 |
| FFmpeg 7.1.5 重封装 | 6 | 12 | 72 | 0 | 0 | 288 |
| 合计 | 54 | 84 | 504 | 144 | 120 | 2,016 |

两种编码各测 8、10、12 位 4:2:0 无损输入。前两组覆盖 `pict`、`vide`、`pict + vide`、`vide + pict`，均额外写入一条 `meta/urim`。每条视觉轨有 6 帧，第一轨时长依次为 40、20、17、43、25、35 ms。双轨时第二轨的画面和时长顺序都反转。元数据三段分别为 40、80、60 ms，包含零字节和非文本字节。

1. Rust 和原版通过公开 API 核对轨道集合、默认 ID、类型、时钟、URI、引用类型、正反向关系、样本内容和时长。ffprobe 通过流 ID 关联 648 个包，另核对大小、SHA-256、DTS、PTS 和时长。URI 和引用的语义仅由前两者核对。
2. Rust 与原版分别使用 1、4 线程按 ID 逐帧解码，FFmpeg 单线程按对应流索引独立解码。三者都和无损源逐字节比较。Rust 逐帧按帧号、帧内最后一个刻度定位，检查像素、序号、时间和时长。
3. FFmpeg 只复制两条视觉轨，逆序写成非分片 MP4，轨道 ID 依次为 17、9。Rust 返回文件顺序，原版这批文件枚举为 9、17，双方 ID 0 都选 17。选轨不能依赖列表下标。原版 `heif_track_get_number_of_repetitions` 对该非循环 `elst` 返回 0，按 [上游约定](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_sequences.h) 应按一轮播放。结果表分列记录 0 和 Rust 的 1。
4. 另有两种编码的七轨测试，分别给两条主轨添加自己的 Alpha、深度，再附一条元数据轨。核心测试覆盖元数据长于画面、禁用轨道、非法引用、样本长度、轨道数量和长时钟边界。这些用例不计入上表。

## 公开回归与边界

[106 份公开 HEIC 清单](heic-public.zh-CN.md)和 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)重跑，12 张结果表与 P10.12 逐字节一致。HEIC 的 101 份静图、202 项输出均一致，另有 5 份控制输入。AVIF 主图 247 条一致、1 条仅 Rust 可读、3 条双方拒读。动画另验 HEIC 的 550 个定位位置、118 个重排位置，以及 AVIF 的 11 条路径、314 帧和 330 个定位位置。公开回归用于发现既有行为变化，上表中的多轨组合来自合成输入。

P10.13 的测试面向自包含、非分片文件。最多 32 条轨道，每轨至多 1,024 条引用、256 个样本描述、1,000,000 个物理样本，每个样本最多 256 MiB，写入使用 32 位偏移。目录可见不代表该轨可解码。只对支持的 `hvc1` 和 `av01` 视觉轨解码。轨道矩阵须为单位矩阵，显示宽高须为整数。[P10.14](sequence-dynamic.zh-CN.md) 另支持 AV1 与 HEVC 混合编码电影。[P10.17](annotations.zh-CN.md) 支持连续及交错附加信息、GIMI 和 TAI。仍不处理音频编解码、外部数据源和任意 MP4 编辑。这里验证 Rust 接口行为，未提供上游 C ABI。

## 复跑

Linux x86-64，原版 libheif 1.23.7、libde265 1.1.3、x265 4.1、dav1d 1.5.1、libaom 3.12.1、FFmpeg 7.1.5。仅将 Rust 读取端的 HEVC 解码器换成 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，原版对照仍用 libde265 1.1.3，54 行结果逐字节相同。P10.8 至 P10.12 的 8 张序列对照表也保持原有结果。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/tracks.py --check
cargo test --locked --workspace --all-features --test sequence_writer
cargo test --locked -p heif-heic -p heif-avif --features encode --lib track_selection_preserves
```
