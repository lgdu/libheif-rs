# P10.9　HEIC 的 B 帧与 HEIC、AVIF 的独立封面

Rust 写出的 48 份动画均可由 libheif 1.23.7 完整读取。原版写出的 48 份中，42 份逐帧一致，另 6 份变时长 HEIC 有重复的显示时间。Rust 对这 6 份拒绝动画轨，仍能读取各自的静态主图。全部 84 份带封面文件的封面像素均与输入相同。

[逐文件记录](sequence-composition.csv) · [公开动画重编码](sequence-public-cover.csv) · [互读程序](../benchmarks/sequence/composition.py) · [兼容性矩阵](compatibility.zh-CN.md)

## 双向互读

| 格式与写入方向 | 动画完整一致 | 确认含 B 帧且时序一致 | 封面一致 | 动画时间表冲突 |
|---|---:|---:|---:|---:|
| HEIC　Rust → libheif | 36 / 36 | 24 | 30 / 30 | 0 |
| HEIC　libheif → Rust | 30 / 36 | 18 | 30 / 30 | 6 |
| AVIF　Rust → libheif | 12 / 12 | 0 | 12 / 12 | 0 |
| AVIF　libheif → Rust | 12 / 12 | 0 | 12 / 12 | 0 |
| **合计** | **90 / 96** | **42** | **84 / 84** | **6** |

这是独立于 [P10.8](sequence-encode.zh-CN.md) 的新增测试。两端分别以 1 和 4 个解码线程读取同一文件，核对尺寸、时基、播放次数、逐帧时长、YUV 和可选的 Alpha。有效组共 810 帧。其中 594 帧无损，另对照输入字节。216 帧质量 75，仅要求两端解码相同文件得到相同像素。每个有效文件再由 Rust 逆序按帧号和末刻度定位，共 3,240 次。24 份循环文件各播放两轮，单轮统计不重复计数。

- 两端各写 48 份文件。画面为 64×64 的 4:2:0 原生平面，分别使用 8、10、12 位，搭配不透明或同位深动态单色 Alpha。每份 9 帧，时基每秒 1,000 刻度。
- 两种格式都测全帧内无损及间隔 3 的低延迟有损编码。两组都用变时长和独立封面。有损组播放两轮。
- HEIC 另测最多连续 1、2、3 个 B 帧的定帧率编码，以及最多连续 2 个 B 帧的变时长编码，全部无损。第一个配置使用间隔 6 且不带封面，另三组间隔 12 且带封面。定帧率为每帧 40 毫秒。
- 封面用独立像素生成，固定 128×64。动画位深为 8、10、12 位时，封面位深分别为 10、12、8 位。两端按静图入口直接取主图，核对原生字节。另测 HEIC 带裁剪的封面。封面不占用媒体刻度和同步样本号。
- FFmpeg 7.1.5 对 42 份时序有效的 HEIC B 帧文件独立解码，跳过静态主图。核对 378 个主轨显示位置，包括 198 幅 B 图像，另核对存在的 Alpha 轨。逐帧比较原生平面及 FFprobe 的 PTS。原版公开解码 API 提供帧时长，绝对显示时间另从时间表和 FFprobe 校验。

## 重排和时间表

[编码器](../crates/native/sequence_encode.rs)按显示顺序接收输入。x265 输出顺序可能不同，每个访问单元携带输入时的编号。Rust 按输出顺序写压缩样本和 `stss` 同步表，为每条轨道分别核对编号。`stts` 提供解码时隙，时隙长度依次采用输入时长。目标 PTS 是对应显示编号之前的时长之和。`ctts` v1 写入每个样本的有符号 `PTS − DTS`，相邻相同偏移合并。无重排时省略该表。末帧时长由媒体总时长减去最后一帧的 PTS 得出。

以 2 个 B 帧的变时长样本为例。输入时长依次为 40、40、17、83、31、31、31、20、41 毫秒，合计 334 毫秒。

| Rust 写入的物理样本号 | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 显示帧号 | 0 | 3 | 1 | 2 | 6 | 4 | 5 | 8 | 7 |
| DTS | 0 | 40 | 80 | 97 | 180 | 211 | 242 | 273 | 293 |
| `ctts` | 0 | +57 | −40 | −17 | +62 | −31 | −31 | +20 | −20 |
| PTS | 0 | 97 | 40 | 80 | 242 | 180 | 211 | 293 | 273 |

**6 份原版文件有相同的冲突。** [libheif 的写入路径](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/sequences/track_visual.cc#L867-L877)按帧号差乘以当前单帧时长计算偏移。这里 x265 在尾部排空，采用最后输入的 41 毫秒。原版的主轨 `stts` 依次是 40、83、40、17、31、31、31、41、20。加上 `ctts` 后，显示时间依次为 0、122、82、122、262、170、201、314、273。样本 1 和 3 共享 122，不能据此恢复唯一的原始播放时间线。原版读回的 9 帧画面与输入一致，但时长与输入不符。Rust 维持重复时间检查，测试明确断言该错误。原版的辅助编码器可能使用不同的重排顺序，逐轨检查。

## 使用范围

- HEIC 的 `SequenceEncoder::with_b_frames(options, count)` 选择闭合 GOP。`count` 为 0 时维持低延迟，1 至 16 表示连续 B 帧上限，关键帧间隔至少为 `count + 2`。编码器按尾段实际长度收尾。`SequenceEncoder::new` 的默认行为保持不变。AVIF 继续使用全帧内或低延迟模式。
- 两种格式用 `set_cover(&image, mode)` 在第一帧之前设置一次不透明封面，使用现有静态平面编码接口的颜色规则和独立的质量参数。使用 `decode_planar` 读取主图，使用 `SequenceDecoder` 读取动画。底层 `SequenceWriter::set_cover` 接受项目单图写入器生成的同编码独立文件。写入器重建 `ftyp`、`meta` 和 `iloc`，静态主图由 `pitm` 指定，压缩数据与动画共享 `mdat`，各自取独立区间。
- 直接封装 HEVC 时，可按解码顺序调用 `push_sample_at` 和 `push_alpha_at`，分别指定从零开始的显示编号。画面时长跟随显示编号。每条轨的编号必须完整且唯一。本批拒绝混合编码、超出有符号 32 位范围的偏移和 HEVC 保留的 `−2³¹` 非输出标记。
- [P10.10](sequence-open-gop.zh-CN.md) 已补齐开放 GOP、分层 B 帧和 `ctts` v0 写入。[P10.11](sequence-auxiliary.zh-CN.md) 已支持透明和派生图封面、预乘 Alpha 与深度轨。后续已增加 [URI 元数据轨](sequence-tracks.zh-CN.md)、[AV1 独立重排和混合编码](sequence-dynamic.zh-CN.md)、[静图集合与深度标定](sequence-depth.zh-CN.md)。仍缺任意编辑列表和音频编解码。兼容 C ABI 另行跟踪。未设置编码耗时和内存门槛。

## 编码器设置与复跑

本轮在 Linux x86-64 上使用 x265 4.1、libaom 3.12.1、libde265 1.1.3 和 dav1d 1.5.1。原版使用公开的序列与主图 API。通过 `heif_sequence_gop_structure_unrestricted` 和 x265 插件参数指定 B 帧数，关闭自适应 B 帧、开放 GOP、场景切换与 B 金字塔。未修改上游源码。

- 分层 B 帧能触发 [P10.7 记录的排空差异](heic-reorder.zh-CN.md)。本轮采用非分层 B 帧。测试的主轨由 FFprobe 确认含有实际 B 帧。
- x265 4.1 编码无损 B 帧时，宽度刚好等于一个编码树单元的图像可能出现右边缘像素差异。8 位画面和 10 位 Alpha 均复现过。后一例在连续 B 帧上限为 9、关键帧间隔为 11 时，第二组从帧号 15 开始出现差异。直接以 libde265 解码裸码流也能复现。Rust 对所有位深的这类单列画面减半单元宽度。16 像素为最小单元，改为关闭整像素运动搜索。原版互读程序对 64 像素宽的 8 位无损 B 帧主轨同样设为 32。小图回归覆盖 16×16、16×32、32×32、64×64 和尾段不足一组的输入。
- [连续 B 帧上限的补充验证](sequence-gops.csv)单独统计 48 份 Rust 无损输出。连续 B 帧上限从 1 逐一取到 16，关键帧间隔取上限加 2。每份含两个完整的闭合 GOP 和三帧尾段。8 位画面不带 Alpha，10 位和 12 位画面带同位深动态 Alpha，全部有独立封面。两端分别以 1、4 线程对照输入，Rust 另核对三个同步帧和 4,608 次跳转。FFmpeg 核对 1,152 帧的 PTS 与像素，主轨共 864 幅 B 图像。
- [公开动画](sequence-public-cover.csv)另用 Rust 添加合成的 128×64 独立封面并无损重编码。`image-sequence.heics` 24 帧中有 22 个非零偏移。Chimera 的 95 帧与 `alpha_video.avif` 的 48 帧保持低延迟。两个读取端分别以 1、4 线程核对 167 帧原始记录及 3 张封面，Rust 另验 668 次跳转。
- 额外将 Rust 的 HEVC 解码后端切换到 [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)，原版仍用 libde265 1.1.3。72 份 HEIC 合成文件复现 66 份完整一致和 6 份重复 CTS。公开动画 24 帧与封面再次通过。另用仅支持 8 位的 x265 4.0 验证序列写入和边界测试。
- [106 份公开 HEIC](heic-public.zh-CN.md)与 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)分别按已有规则回归。12 份结果表与 P10.8 一致，包括既有负例和已知差异。未将静图清单计入动画编码样本数。

沿用 [P10.8 环境与数据目录](sequence-encode.zh-CN.md#复跑)，使用小端主机、FFmpeg 和 FFprobe。运行下列命令时媒体都放在临时目录。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/composition.py --check
python3 benchmarks/sequence/composition.py --sweep --check
python3 benchmarks/sequence/public.py --with-cover --check \
  --heic-data target/heic-public/data --avif-data target/avif-iso/official
cargo test --locked -p heif-core --test sequence_writer
cargo test --locked -p heif-heic -p heif-avif --features encode --lib sequence_encode
```
