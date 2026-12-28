# P10 · HEIC 动画轨道与逐帧解码

**公开样本的 24 帧全部通过三方对照。** Rust、libheif 和 FFmpeg 读取的压缩样本、帧时长和可见 Y、Cb、Cr 平面逐帧一致。全片 2 秒，共 11,059,200 个 8 位分量，差异为 0。[逐帧 CSV](heic-sequence.csv)记录每帧的整数时钟、同步标志、压缩长度和两组 SHA-256。

## 样本和对照方法

[heic.fyi](https://heic.fyi/heic-sample-files) 的 `image-sequence.heics` 已计入 [106 份公开输入](../benchmarks/heic-public/samples.csv)。同一个文件既有静态封面，也有独立的动画轨。原有[静图回归](heic-public.zh-CN.md)继续检查默认入口的 RGB8 封面。这里单独验证 `moov` 里的 `pict` 轨，文件数不重复计算。

| 项目 | 实测值 |
|---|---|
| 输入 | 70,512 字节，SHA-256 为 `2473a42f107257b59afd961e7281f5ea65004219691aaf922d414f168a99a53a` |
| 轨道 | ID 1，`hvc1`，640 × 480，全范围 8 位 4:2:0 |
| 电影时钟 | 每秒 1,000 刻度，时长 2,000 |
| 媒体时钟 | 每秒 12,288 刻度，每帧 1,024 刻度，即 1/12 秒 |
| 时间线 | 首帧 PTS 0，末帧 PTS 23,552，结束边界 24,576。按整数比较 |
| 压缩样本 | 24 个，共 41,891 字节。第 0 帧为唯一同步帧，1 帧 I 后接 23 帧 P |
| 原生像素 | 每帧 Y 为 307,200 字节，Cb、Cr 各 76,800 字节。三个平面分别逐字节比较，再按 Y、Cb、Cr 顺序计算整帧摘要 |

在 Linux x86-64 上，Rust 和 libheif 1.23.7 共用 libde265 1.1.3，分别设置 1 和 4 个解码线程。独立对照使用 FFmpeg 7.1.5 的原生 `hevc` 解码器，设为 1 线程。本轮只验证正确性。所有帧按播放顺序拼接的原生 YUV 的 SHA-256 为 `6e8bdde55c379d0b036ca91eec0612793839116208db473a08fda086201eed7d`。

1. [Rust 工作进程](../benchmarks/heic-public/sequence.rs)从 `HeicTrack::samples` 读取原始样本，另开 `SequenceDecoder` 顺序解码。逐帧核对显示编号、物理样本号与轮次。
2. [libheif 工作进程](../benchmarks/heic-public/reference.cc)分别在独立上下文调用 `heif_track_get_next_raw_sequence_sample` 和 `heif_track_decode_next_image`。直接对照样本和图像时长。原版解码接口仅提供时长，在此无空白、无重排、等同完整媒体的片段上，从 0 累加得到 PTS。
3. [对照脚本](../benchmarks/heic-public/sequence.py)用 ffprobe 分别检查压缩包和解码帧的 PTS、时长、关键帧、包位置及格式。按包偏移回读文件，对照两端压缩字节及 ffprobe 的包摘要。FFmpeg 显式选 `0:1`，跳过 `0:0` 封面，禁用自动格式转换及补帧。检查所有输出正好在第 24 帧后结束。

作为额外检查，单独将 Rust 一侧的动态库换为 [libde265-rs](https://github.com/lgdu/libde265-rs) 的本地 release 构建以及系统的 libde265 1.0.15，分别用 1、4 线程核对 24 帧，时序和像素均不变。两种替换库均通过 6 组自制序列测试。libde265-rs 构建的共享库 SHA-256 为 `994e8d98a2ee27ed3b7a4e028c41343330d8ee174a6e4ab62aeb48ae15ff66c0`。

## Rust 用法

```rust
fn read_animation(data: &[u8]) -> Result<(), heif_heic::DecodeError> {
    let decoder = heif_heic::SequenceDecoder::with_threads(data, 4)?;
    let timescale = decoder.timescale();
    for frame in decoder {
        let f = frame?;
        println!("frame {} pts {} duration {} scale {} bytes {}",
                 f.index, f.pts, f.duration, timescale, f.image.bytes.len());
    }
    Ok(())
}
```

- `heif_core::HeicTrack::parse` 借用压缩数据。`samples` 给出未剪辑的样本表。`frame_timing` 和 `frame_at_pts` 查单轮显示时间线。`sample_at_pts` 查物理媒体。时间区间含起点、不含终点。
- `SequenceDecoder::new` 默认单线程、播放一轮。`with_threads` 接受 1 到 64 个颜色轨线程。`with_playback(data, threads, max_plays)` 按文件声明重复，最多播放指定轮数。`play_index`、`index`、`sample_index` 分别表示从 0 开始的轮次、本轮显示编号和物理样本号。`pts` 跨轮连续。
- 颜色、Alpha 和深度轨各用一个有状态的解码器，辅助轨各设单线程。帧持有紧密排列的原位深平面，单色辅助值保留编码范围。解码器校验输出画面对应的输入序号，段末排空。编辑从预测帧开始时先从首帧恢复参考画面，跳过预读帧的像素复制。出错后迭代结束。
- [自制小码流测试](../crates/heif-heic/tests/sequence.rs)另验 1、2、4 字节长度前缀、32/64 位块偏移、3/3/5 刻度变帧率、片段内裁剪、空白和重复、10 位 4:2:0 及同步的 8 位单色 Alpha 和深度。公开动画只有一条 8 位颜色轨，辅助轨和 10 位结果仅有自制测试覆盖。

`AvifTrack` 和 `HeicTrack` 共用 `VisualTrack`。原有 `AvifSample`、`AvifFrameTiming`、`AvifTrackKind` 名称继续可用。`track.av1_config` 仍可直接读取，配置已移入只读的 `Av1Entry`，原先直接解构或改写该字段的代码需要调整。

## 支持边界

仅支持非分片、自包含、逐行扫描的 `hvc1` 图像轨。`hvcC` 必须提供 VPS、SPS、PPS。保留 AVIF 共用的时钟、样本大小与偏移、辅助引用和编辑检查。[P10.12](sequence-timeline.zh-CN.md) 支持正向变速、定格、非整数媒体刻度、部分末轮及同尺寸多样本描述切换。每个样本包含一幅图像，首个样本需为随机访问画面。[P10.7](heic-reorder.zh-CN.md) 已支持 `ctts` v0/v1 和 B 帧重排。拒绝 `hev1` 带内参数集、跨尺寸或跨编码格式切换、加密或外部媒体。

[P10.6 随机跳转](heic-seek.zh-CN.md)已支持按帧号或时间戳定位、跨轨同步点检查、异常回退和单条对齐的缩略图轨索引。[P10.8 序列写入](sequence-encode.zh-CN.md)已验证这 24 帧的无损重编码。[P10.9](sequence-composition.zh-CN.md)另用 B 帧重编码，添加独立静态封面并交叉读取。[P10.11](sequence-auxiliary.zh-CN.md) 已支持透明和派生图封面、预乘 Alpha 与深度轨。[P10.13](sequence-tracks.zh-CN.md) 增加按 ID 选轨、视频和元数据轨、双向引用及物理样本访问。仍缺兼容 C ABI。主图入口与动画入口独立，主图解码结果不替代动画帧。

## 复跑

按[原版构建说明](guide/performance.md#benchmark-upstream-libheif-on-linux)准备 Rust 和原生库。需要能枚举封面和动画两个流的 ffprobe、FFmpeg，以下步骤用 7.1.5 验证。首次运行可用 `--download` 获取并校验清单内的公开样本。已有缓存时去掉该参数，或以 `--data` 指向包含 `heic.fyi` 的目录。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/heic-public/build.sh
cargo test --locked -p heif-core -p heif-avif -p heif-heic --test sequence
python3 -m unittest discover -s benchmarks/heic-public -v
python3 benchmarks/heic-public/sequence.py --download --check
python3 benchmarks/heic-public/replay.py --download --check
```

输出分别写入 `target/heic-public/sequence.csv` 和 `target/heic-public/results.csv`。仓库只保存清单、摘要和自制测试流。[同批 AVIF 回归](avif-alpha.zh-CN.md)的 251 条主图路径中，247 条与原版一致，1 条仅 Rust 可读，3 条双方拒绝。另验 [11 条动画路径](avif-sequence.zh-CN.md)的 314 个有效帧、预期错误、跳转、剪辑和延迟输出。所有结果与上批基线一致。

如需在 Linux 上复核替换库，先完成上述三方对照，将 `DE265_RS_LIB` 设为含 `libde265.so.0` 的目录。以下命令仅在 Rust 进程切换库，`ldd` 用于确认其实际加载路径。`cmp` 比较完整的轨道头、24 个帧头及所有可见像素。

```sh
work=target/heic-public
sample="$work/data/heic.fyi/image-sequence.heics"
"$work/bin/reference" "$sample" 1 sequence > "$work/reference.bin"
LD_LIBRARY_PATH="$DE265_RS_LIB" ldd "$work/bin/rust" | grep libde265
for threads in 1 4; do
    LD_LIBRARY_PATH="$DE265_RS_LIB" "$work/bin/rust" "$sample" "$threads" sequence > "$work/rust-$threads.bin"
    cmp "$work/reference.bin" "$work/rust-$threads.bin"
done
```
