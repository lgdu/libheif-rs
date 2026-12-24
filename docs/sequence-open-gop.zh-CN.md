# P10.10　HEIC 开放 GOP、分层 B 帧和无符号显示偏移

**面向 libheif 1.23.7 播放时，建议用非分层 B 帧。需要循环时保留默认 `ctts` v1。** 开放 GOP 可以单独启用。分层 B 帧在 Rust 和 FFmpeg 中完整读回，原版的 libde265 插件在同一批文件上少交付了 60 帧。

[逐文件结果](sequence-open-gop.csv) · [复跑程序](../benchmarks/sequence/open_gop.py) · [兼容性矩阵](compatibility.zh-CN.md) · [P10.9 基线](sequence-composition.zh-CN.md)

## 交叉验证结果

下表按文件统计。每份文件只计一轮，1 和 4 个解码线程分别核对。FFmpeg 以单线程独立解码，并由 FFprobe 读取显示时间和压缩样本位置。

| 输入与写入端 | 帧数 | Rust 完整 | FFmpeg 完整 | 原版 libheif 完整 | 原版实交帧数 |
|---|---:|---:|---:|---:|---:|
| 合成，Rust 写入 | 816 | 48/48 | 48/48 | 24/48 | 780 |
| 合成，libheif 写入 | 408 | 24/24 | 24/24 | 12/24 | 390 |
| 公开动画，Rust 重编码 | 192 | 8/8 | 8/8 | 4/8 | 186 |
| **总计** | **1,416** | **80/80** | **80/80** | **40/80** | **1,356** |

- 72 份合成文件均为 64×64，无损 4:2:0，8、10、12 位，分别带或不带同位深动态 Alpha。每份 17 帧，关键帧间隔 8，最多连续 3 个 B 帧。每种组合分别启用或关闭开放 GOP 和 B 金字塔。Rust 同时测 `ctts` v0/v1、变帧时长。原版通过公开序列 API 及 x265 插件写入 `ctts` v1、每帧 40 毫秒。原版变帧率重排会产生[重复显示时间](sequence-composition.zh-CN.md)，该组继续保留在 P10.9 负例中。
- 8 份公开动画输出来自同一份 [image-sequence.heics 的 24 帧源记录](heic-sequence.csv)，尺寸 640×480，每帧 1,024/12,288 秒，关键帧间隔 12。核对源记录的逐帧 YUV 摘要和实际时长。单独添加的 128×64 静态封面在全部 80 份文件中通过两端检查。
- 原生像素、逐帧显示时间、时长、同步表和末帧排空分别验证。Rust 对每帧按帧号和结束前一个刻度逆序跳转，两种线程数合计 5,664 次。所有帧号与物理样本号均从 0 开始。未设置编码性能门槛。

## 开放 GOP 和分层结构

[编码器](../crates/native/sequence_encode.rs)接收显示顺序的画面，在首帧写入 IDR。开放 GOP 后续关键帧使用 CRA，解码时可能先遇到 CRA，再遇到显示时间更早的 RASL。主轨和 Alpha 轨分别按实际 NAL 类型写 `stss`。跳转到 RASL 时从更早的可用同步点解码，跳转到 CRA 时跳过无法独立恢复的 RASL。[跨轮测试](../crates/native/sequence_encode_tests.rs)检查实际起点、目标画面、透明度和后继帧。

17 帧合成文件中，开放 GOP 的物理同步样本为 0、5、13，对应显示帧 0、8、16。公开动画为物理样本 0、9 对应显示帧 0、12。通过 FFprobe 的 `pkt_pos` 将码流里的 VCL NAL 和解码帧的 `pict_type` 对齐，检查参考与非参考 B 帧。80 份主轨共 76 个 CRA、228 个 RASL、924 幅 B 图像，其中 168 幅是参考 B 图像。这里的分层采用 x265 的 `bBPyramid`，未提供任意参考图或可独立抽取的时间子层配置。

另做[45 份分层边界测试](sequence-pyramid-limits.csv)，使用 8、10、12 位动态 Alpha，逐个设置连续 B 帧上限 2 到 16，开启开放 GOP、变时长与 `ctts` v0。关键帧间隔为 `2 × (上限 + 1)`，在第二个同步帧后再输入两帧即结束。Rust 和 FFmpeg 的 1,035 帧均与输入一致，主轨共 405 个 RASL。这组只检查两端的边界行为，单独计数。

## `ctts` v0 的时间补偿

[封装器](../crates/heif-core/src/sequence/write.rs)保留解码顺序，按显示编号查输入时长的前缀和，得到目标 PTS。令 `delta = PTS − DTS`。

| 版本 | 写入值 | 播放起点 |
|---|---|---|
| v1，默认 | 有符号 `delta` | 0 |
| v0 | 无符号 `delta + shift`，其中 `shift = max(0, −min(delta))` | 用 `elst.media_time = shift` 抵消时间偏移 |

例如 17 帧开放 GOP 分层文件的前五个有符号偏移是 0、140、0、−57、−83 毫秒。v0 写入 83、223、83、26、0，从 83 毫秒开始播放，首帧仍在 0 出现。28 份 v0 文件的 504 帧均恢复了目标 PTS。主轨与 Alpha 分别求最小偏移。无重排时省略 `ctts`。`elst` 在媒体起点超过有符号 32 位时使用 64 位格式，偏移无法装入 u32 时返回错误。[封装测试](../crates/heif-core/tests/sequence_writer.rs)覆盖不同排列、有限与无限循环、最大无符号偏移和溢出。

**循环播放限制**　[原版只对媒体起点为零的特定编辑列表识别循环次数](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/sequences/track.cc#L1124-L1206)。28 个带起点补偿的文件返回的重复次数为 0，按其接口约定单次播放。另测开放与闭合 GOP 各两份非分层文件，设置两轮播放。Rust 四份都完成两轮，原版 v1 两份完成两轮，v0 两份各播放一轮。此控制组单独计数。

## 原版缺帧与诊断

| 结构 | 文件数 | 原版缺少的显示帧号 | 合计缺帧 |
|---|---:|---|---:|
| 非分层 | 40 | 无 | 0 |
| 合成，闭合 GOP 分层 | 18 | 7、15 | 36 |
| 合成，开放 GOP 分层 | 18 | 16 | 18 |
| 公开动画，闭合 GOP 分层 | 2 | 11、23 | 4 |
| 公开动画，开放 GOP 分层 | 2 | 23 | 2 |

原版读取分层组时返回 `Did not decode all frames`。逐帧按唯一 YUV 内容匹配到输入位置，再检查该位置的 Alpha 和时长。闭合 GOP 丢帧后，原版写出的 3 份双轨文件共 24 个位置的 Alpha 与画面错配。Rust 写出的 12 份闭合分层变时长文件共 72 个位置的返回时长与对应画面不符。这些计数属于同一批缺帧文件。

[libde265 1.1.3 的 `de265_get_next_picture`](https://github.com/strukturag/libde265/blob/v1.1.3/libde265/de265.cc#L429-L464)已经从队列取走画面。[libheif 1.23.7 的插件](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/plugins/decoder_libde265.cc#L431-L485)转换图像后又调用 `de265_release_next_picture`。若队列里已有下一幅画面，第二次释放会把它跳过。

[隔离诊断构建](../benchmarks/sequence/build_diagnostic.py)使用相同对象文件，仅重编该插件的副本，把取图改为 `de265_peek_next_picture`，保留转换后的释放。使用独立库名和读取程序，逐一读回相同的 80 份文件，两种线程数均交付全部 1,416 帧，像素和时长均恢复一致。该构建仅用于原因验证，上表和 CSV 的 `libheif` 列全部采用未修改的版本。

## 复跑

Linux x86-64 小端，libheif 1.23.7、libde265 1.1.3、x265 4.1、FFmpeg 与 FFprobe 7.1.5。沿用 [P10.8 的构建环境与样本目录](sequence-encode.zh-CN.md#复跑)，使用 `target/heic-public/data/heic.fyi/image-sequence.heics`。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/open_gop.py --check --limits
cargo test --locked -p heif-core --test sequence_writer
cargo test --locked -p heif-heic --features encode --lib sequence_encode
```

需要对照插件的取图逻辑时，运行下列附加检查。正式读取程序仍会同时执行。

```bash
python3 benchmarks/sequence/build_diagnostic.py
python3 benchmarks/sequence/open_gop.py --check \
  --diagnostic-reader target/sequence-diagnostic/read-peek
```

[106 份公开 HEIC](heic-public.zh-CN.md)和 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)单独回归，保留已有异常输入和差异。12 张结果表与 P10.9 逐字节一致。
