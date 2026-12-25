# P10.19　旧式 AVIF 动画透明轨

Chromium 的 `star-animated-8bpc-with-alpha.avif` 现在可以显式读出 **5 帧颜色和 Alpha**。每帧 159 × 159，时长 1/30 秒。126,405 个 Alpha 值与 libavif 和 Chromium 逐个相同。libheif 1.23.7 的动画接口返回相同的 YUV 和时长，但没有 Alpha 通道。默认入口延续 [P10.18 的严格行为](sequence-players.zh-CN.md)。

## 何时使用

`heif_core::AvifTrack::parse_with_legacy_alpha` 只解析轨道。需要像素时，在启用原生 AVIF 解码的构建中可使用以下入口。普通文件仍按标准路径解析。

```rust
use heif_avif::{SequenceDecoder, SequenceOptions};

let options = SequenceOptions {
    threads: 4,
    frame_delay: 4,
    ..Default::default()
};
let decoder = SequenceDecoder::with_legacy_alpha(&bytes, options)?;
for frame in decoder {
    let frame = frame?;
    // frame.alpha 是原始覆盖平面，frame.depth 单独保存深度。
    // 如需全范围 Alpha，使用可变帧并调用 frame.expand_alpha_to_full_range()?。
}
```

`SequenceMovie::parse`、`AvifTrack::parse`、`SequenceDecoder::new` 和按 ID 选轨的 `with_track` 均保持严格。写入端仍生成带类型的辅助轨。此次仅新增 Rust 读取入口，未增加 C ABI。

## 如何区分透明和深度

旧文件中的 `tref/auxl` 只能说明辅助轨指向哪一条主轨。两条轨都标为 `pict`，样本描述中没有 `auxi`。单色平面、尺寸和时间对齐可以同时出现在 Alpha 和深度轨中。兼容入口还要求以下证据同时成立。

1. 文件声明 `avis`。恰有两条启用的 `pict` 轨，每条只有一个 `av01` 描述。主轨没有引用，另一条轨仅有一条指向它的 `auxl`。两条轨均不能携带冲突的 `auxi`。
2. 静图目录恰有主图和一张辅助图。唯一的辅助引用指回主图，`auxC` 明确声明 `urn:mpeg:mpegB:cicp:systems:auxiliary:alpha`。不接受预乘、缩略图、额外辅助图、变换或选层。
3. 两张静图都只占一个本地文件区间，分别与对应轨道的首个同步样本共享偏移和长度。两边的尺寸、`av1C` 都要匹配，首样本也必须排在显示顺序首位。Chromium 原件的主图位于 `[3673, 4090)`，Alpha 位于 `[1692, 2052)`。检查借用切片的地址和长度，独立封面即使字节完全相同也不能作证。静图 ID 和轨道 ID 无须相等。
4. 颜色轨为非单色，辅助轨为单色。继续校验逐帧尺寸、时间和编辑映射。读取后保留实际的 `pict` 标识，用 `SequenceTrackKind::Alpha { master }` 表达已确认的用途。

[合成用例](../crates/heif-core/tests/sequence_legacy.rs)还验证了轨道倒序、静图与轨道 ID 交叉、缺失静图、未知用途、错误目标、自引用、额外深度轨、时间不齐及配置不一致。证据不足时返回错误。标准 `auxv` 和 `auxi` 深度轨仍走深度路径。

## 三方对照

[逐帧结果与摘要](sequence-legacy-alpha.csv)覆盖 7 份 AVIF 的一次播放，共 78 帧。Rust 分别以 1 线程和 4 线程解码，帧延迟上限分别为 1 和 4。两次输出一致。每次按逆序对每帧查找帧号和帧内最后一个时间刻度，共 312 次，逐项核对帧号、媒体样本号、PTS、时长和原生平面。循环次数另见[外部播放记录](sequence-players.csv)。

| 输入 | 帧数 | Rust 兼容入口 | libheif 1.23.7 | libavif | Chromium 156.0.8078.79 |
|---|---:|---|---|---|---|
| Chromium 旧式透明星形 | 5 | 颜色和 Alpha | 仅颜色 | Alpha 一致 | Alpha 一致 |
| Netflix `alpha_video.avif` | 48 | 限幅 Alpha，可展开 | 原始值一致 | 展开后相同 | 原始值相同 |
| AOMedia `colors` 透明版本 | 5 | 颜色和 Alpha | 原始值一致 | Alpha 一致 | Alpha 一致 |
| AOMedia `colors` 深度版本 | 5 | 颜色和深度 | 深度一致 | 无 Alpha | 全不透明 |
| Chromium 星形循环对照，3 份 | 15 | 仅颜色 | 一致 | 无 Alpha | 全不透明 |

- 原版和 [libavif 固定版本](https://github.com/AOMediaCodec/libavif/tree/5fe987bb5a79625e084b92675b7f4193a3ad815e)的 78 帧 YUV、尺寸和时长均与 Rust 相同。原版另用独立深度接口核对 112,500 个深度值。libavif 输出的 58 帧 Alpha 均与 Rust 全范围值一致。
- Chromium 通过 WebCodecs `ImageDecoder` 解码，再从 `OffscreenCanvas` 读回每个 Alpha 字节。58 帧与 Rust 原始 Alpha 相同，另外 20 帧全为 255。尺寸一致，时间戳与时长各允许 1 微秒取整误差。浏览器 RGB 经过颜色转换和预乘，不参与原生 YUV 比较。
- Netflix 样本的 48 帧中有 45 帧的原始值与展开值不同。CSV 分开记录原生辅助平面、全范围 Alpha 和浏览器 Alpha 的 SHA-256。深度只填入原生辅助平面列。

### 同像素、不同用途的反例

AOMedia 的 `colors-animated-8bpc-{alpha,depth}-exif-xmp.avif` 两份原件仅两处用途声明不同，逐帧 YUV 和单色平面完全相同。[复跑脚本](../benchmarks/sequence/legacy.py)先验证这一点，再对两份文件分别改变轨道标识或隐藏 `auxi`，静图 `auxC` 与媒体载荷保持原样。

| 静图 `auxC` | 轨道标识 | 轨道 `auxi` | Rust 兼容入口 | libheif | libavif | Chromium |
|---|---|---|---|---|---|---|
| Alpha | `auxv` | 缺少 | 拒读 | 仅颜色 | Alpha | Alpha |
| Alpha | `pict` | Alpha | 拒读 | 仅颜色 | Alpha | Alpha |
| Alpha | `pict` | 缺少 | Alpha | 仅颜色 | Alpha | Alpha |
| 深度 | `auxv` | 缺少 | 拒读 | 仅颜色 | Alpha | Alpha |
| 深度 | `pict` | 深度 | 拒读 | 仅颜色 | 仅颜色 | 全不透明 |
| 深度 | `pict` | 缺少 | 拒读 | 仅颜色 | Alpha | Alpha |

[6 个变体](sequence-legacy-controls.csv)各 5 帧，单独统计。**静图声明深度但轨道缺少 `auxi` 的两种变体，libavif 和 Chromium 都将原始深度值作为了 Alpha。** 这 10 帧的输出逐帧匹配透明版，说明仅按浏览器表现推断用途会误判。标准深度原件在三方均未输出透明度。Rust 只接受第三行，像素和时间与标准透明版完全一致。

对变体，脚本先向原版请求 Alpha 并确认缺少通道，再逐帧核对颜色和时长。libavif 的整段输出和浏览器的逐帧尺寸、时间与 Alpha 摘要分别与两份原件比对。表中结论限于本次版本和样本。原件、临时变体和解码像素均不入库。

## 回归与复跑

公开主图结果与 [P10.18](https://github.com/lgdu/libheif-rs/commit/e7dda66ca7402ab1c802a3fa11a7e737508d0586) 一致。[106 份 HEIC](heic-public.zh-CN.md) 中 101 份静图的 202 个输出一致，另有 5 份控制输入。[251 条官方 AVIF 路径](avif-official.csv)中 247 条主图一致，1 条仅 Rust 可读，3 条双方拒读。本轮复跑的 14 张历史表共 1,974 行，逐字节一致。另验 4 份透明图的 1 线程和 4 线程输出。

| 历史回归 | 复跑结果 |
|---|---|
| 公开主图、Alpha 精度与动画，12 张表 1,910 行 | [AVIF 动画](avif-tracks.csv) 11 条路径共 314 帧、330 个跳转位置、11 次延迟重放和 9 组编辑，含只能读取首帧的负例。[HEIC 动画](heic-sequence.csv) 24 帧、550 个跳转位置、36 个辅助轨位置和 118 个重排位置 |
| [HEIC 与 AVIF 公开动画](sequence-dynamic-public.csv)，19 行 | 统一解码入口的 864 帧和 108 次跳转，保留缺失 Alpha 的已知结束状态 |
| [外部播放器](sequence-players.csv)，45 行 | 12 份原件与 28 份双轨重封装，默认严格入口继续拒读旧式透明星形 |

按 [README](../README.md) 准备本地依赖、Cargo 离线缓存及 dav1d 1.5.1。另需 Chromium 和安装了 Playwright 的 Python 3 环境。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo test -p heif-core --test sequence_legacy
python3 benchmarks/sequence/legacy.py --data target/sequence-players/data --fetch --check
```

首次运行按[播放样本清单](../benchmarks/sequence/player-samples.csv)和[官方样本清单](../benchmarks/avif-gain/official.json)下载并校验缺少的文件。已有官方集可传 `--avif-data target/avif-iso/official` 复用深度文件。离线复跑去掉 `--fetch`，用 `--archive` 指定固定版 libavif 源码压缩包。浏览器默认路径为 `/usr/bin/chromium`，可用 `--chromium` 修改。浏览器只接收本地数据。两张 CSV 默认写入 `target/sequence-interop/`，`--check` 逐字节比对仓库记录。
