# P10.6 · HEIC 动画随机跳转

**8 份公开动画的 550 个显示位置全部通过。** Rust 在 1、4 线程下共做 3,300 次跳转。按帧号、首刻度、末刻度定位后，目标帧及后继帧均与顺序解码和 FFmpeg 一致。4 份文件可以从多个同步点起播，298 个位置实际从非零样本开始解码。[逐帧记录](heic-seek.csv)可查看每次起点、时长和原生像素摘要。

## 调用方式

```rust
fn seek(data: &[u8], number: u64) -> Result<(), heif_heic::DecodeError> {
    let mut cursor = heif_heic::SequenceDecoder::with_threads(data, 4)?.into_cursor();
    let f = cursor.seek_frame(number)?;
    let end = f.pts + u64::from(f.duration);
    let same = cursor.seek_timestamp(end - 1)?;
    assert_eq!((same.play_index, same.index), (f.play_index, f.index));
    println!("start {:?}, media ticks {}..{} / {}",
             cursor.last_seek_start(), f.pts, end, cursor.track().presentation_timescale());
    let _next = cursor.next().transpose()?;
    Ok(())
}
```

- `into_cursor()` 保留当前进度。`seek_frame` 使用从零开始的跨轮显示帧号。`seek_timestamp` 使用 `track.presentation_timescale()` 定义的播放刻度，区间含起点、不含终点。`with_playback` 设置播放轮数上限。显示编号 `index` 在每轮内计数，`sample_index` 对应剪辑前的物理样本。
- 成功后 `next()` 读取下一显示帧。空白段、越界帧号和越界时间戳会返回错误并保留位置。解码失败后可重新显式跳转。到达末尾也可以往回跳。
- `nearest_sync_sample` 按显示顺序查找颜色、Alpha、深度共同声明的同步点。输入与返回值均为颜色轨的物理样本号。`last_seek_start` 返回实际起播的颜色样本号。`thumbnail_track` 可以取得一条通过 `tref/thmb` 关联且时间对齐的缩略图轨，它不参与主轨起点选择。

## 公开输入与验收

在[原有 24 帧样本](heic-sequence.zh-CN.md)上增加 7 份 [Nokia 图库](https://nokiatech.github.io/heif/gallery.html)与[对照页](https://nokiatech.github.io/heif/comparison.html)的文件。[清单](../benchmarks/heic-public/seek-samples.csv)固定来源、字节数、SHA-256、流号、轨道 ID、声明和预期起点。以下编号均从零开始。C001 和 C032 画面相同，时基不同，按文件分别测试。

| 文件 | 画幅 | 帧数 | 每帧刻度 / 每秒刻度 | 实际可用起点 | 非零起播位置数 |
|---|---|---:|---:|---|---:|
| image-sequence.heics | 640×480 | 24 | 1024 / 12288 | 0 | 0 |
| sea1_animation.heic | 256×144 | 120 | 40 / 1000 | 0 至 112，每 16 帧 | 104 |
| starfield_animation.heic | 256×144 | 120 | 40 / 1000 | 0 至 112，每 16 帧 | 104 |
| candle_animation.heic | 256×144 | 120 | 40 / 1000 | 0、60 | 60 |
| bird_burst.heic | 640×360 | 90 | 25 / 750 | 0、60 | 30 |
| rally_burst.heic | 640×360 | 60 | 30 / 750 | 0 | 0 |
| C001.heic | 1280×720 | 8 | 200 / 1000 | 0 | 0 |
| C032.heic | 1280×720 | 8 | 9000 / 90000 | 0 | 0 |

[工作进程](../benchmarks/heic-public/seek.rs)先顺序解码，在同一游标上按末帧、首帧、倒数第二帧、第二帧的顺序交替跳转。逐项检查编号、PTS、时长、格式、平面、实际起点及下一帧或文件末尾。[对照程序](../benchmarks/heic-public/seek.py)使用 FFprobe 核实轨道、包时钟及同步标志，再用 FFmpeg 7.1.5 原生 HEVC 解码器顺序解码，并对全部 550 个位置分别执行输入端 `-ss`。保留输入的 `yuv420p` 或 `yuvj420p`，逐字节比较一次遍历的 104,924,160 个可见分量。Rust 使用 libde265 1.1.3。FFmpeg 的随机访问另与自身顺序结果对照，内部起点无需相同。libheif 三方逐帧对照限原有 24 帧。

## 如何选择起点

1. 把目标显示位置还原到物理样本。向前查找所有解码轨共同声明的最近同步点，在每条轨验证访问单元的边界和 NAL 类型。支持 BLA、IDR、CRA 类型。本组测试的解码顺序与显示顺序相同，未单独验证 BLA。带前导图像的重启见 [P10.7](heic-reorder.zh-CN.md)。
2. 部分 Nokia 动画的中途起点为 `TRAIL_R`。仅接受基础时间层的单个可显示 I 切片，且 `sgpd` 与 `sbgp` 中的 `refs` 必须完整覆盖所有样本。要求每组起点无引用、ID 等于从 1 开始的样本号，组内后续帧只引用该起点。复杂或残缺的分组不用于此优化。这项检查依赖文件声明的引用关系，未实现任意 HEVC 参考图集分析。
3. 有一条轨不能独立重启就继续向前查。重建解码器并重送参数集，预读时跳过输出复制。非零起点的实际解码重试最多三次，最后从零开始。资源超限立即返回错误。非法样本索引和越界数据仍会被拒绝。
4. C001、C032 没有 `stss`，容器默认所有样本同步。首帧后缺少上述独立起播依据，14 个位置保守回到 0。记录中的 `declared`、`start` 和 `fallback` 分别表示最近声明、实际起点和两者是否不同。这类回退不能据此判定文件损坏。

## 三轨和异常标记

[合成用例](../benchmarks/heic-public/seek_aux.py)用 x265 无损生成 12 帧 10 位颜色、8 位单色 Alpha 与深度，时基分别为 1200、2400、600，关键帧间距分别为 2、3、6，按深度、Alpha、颜色顺序封装。三份流只改变同步表。[36 个位置](heic-seek-aux.csv)共 216 次 Rust 跳转，三轨分别与已知像素和 FFmpeg 顺序解码一致。

| 条件 | 样本 6 至 8 的起点 | 样本 9 至 11 的起点 |
|---|---:|---:|
| 颜色 CRA 与两条辅助轨 IDR 对齐 | 6 | 6 |
| 误报 9 为共同同步点，颜色和深度实为预测帧 | 6 | 6 |
| 深度轨漏标 6 | 0 | 0 |

正常流另做 36 次 FFmpeg 单轨定位并核对后继。异常标记流以 FFmpeg 顺序输出为准。[Rust 测试](../crates/heif-heic/tests/sequence/seek.rs)还覆盖单条辅助轨误报、循环上限、剪辑跨段、空白、错时缩略图、损坏样本与出错后重新定位。[后续对照](heic-reorder.zh-CN.md)补充了公开的 Alpha 双轨动画和带 `ctts` 的 B 帧。深度仍使用自制流。

## 复跑

按[公开 HEIC 回归](heic-public.zh-CN.md)构建工作进程。准备 FFmpeg 与 FFprobe 7.1.5，合成测试需要支持 10 位和单色的 libx265 编码器。下载只按清单取样，校验后保存在 `target`，后续可省略 `--download`。

```sh
bash benchmarks/heic-public/build.sh
cargo test --locked --offline -p heif-heic --test sequence
python3 -m unittest discover -s benchmarks/heic-public
python3 benchmarks/heic-public/seek.py --download --check
python3 benchmarks/heic-public/seek_aux.py --check
```

本轮另复跑 [106 份公开 HEIC](heic-public.csv) 和 [251 条官方 AVIF 路径](avif-official.csv)，与已记录基线逐项相同。原 24 帧文件在两套 HEIC 测试中复用，7 份新增动画独立统计。结果仅用于功能正确性，未测跳转耗时或内存。
