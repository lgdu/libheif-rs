# P10.7 · HEIC 的显示顺序与随机访问

**118 个显示位置通过验证。** 两份公开文件提供 25 个位置，8 组本地无损测试提供 93 个位置。Rust 在 1、4 线程下分别按帧号、首个刻度和最后一个刻度定位。708 次跳转均从目标帧核对到片尾，共比较 4,668 帧，像素、物理样本号和剪辑后的时间都与顺序解码一致。34 个位置从中途起播。

**与 libheif 1.23.7 的差异仍然存在。** 108 个位置能在原版的输出中找到对应画面，YUV 和随图返回的 Alpha 逐字节相同。其余 10 个位置在原版缺帧，Rust 以无损源平面和 FFmpeg 的独立解码验证。这个计数按剪辑后的显示位置统计，包括重复选段。原版 API 返回帧时长，无法直接读取剪辑后的 PTS。

[逐帧结果](heic-reorder.csv) · [复跑程序](../benchmarks/heic-public/reorder.py) · [离线测试](../crates/heif-heic/tests/sequence/reorder.rs) · [兼容性矩阵](compatibility.zh-CN.md)

## 原版对照

在 Linux x86-64 上，Rust 与 libheif 1.23.7 共用 libde265 1.1.3。原版通过 [C API](../benchmarks/heic-public/reference.cc) 分开读取物理样本和解码图像。主轨 122 个物理样本的字节及 `stts` 时长一致。图像解码分别启用和忽略编辑列表，两种设置在 1、4 线程下得到相同的原版输出。下表中含 B 帧的 8 组测试，原版均在结束前报告 `Did not decode all frames`。本次保留报错前的图像，用已知平面逐帧定位，跳过缺帧后逐一核对其余画面。这些结果限定于这套版本、插件和样本。

| 文件或用例 | Rust 显示位置 | 原版交付图像 / 主轨物理样本 | 有原版对应画面 | 验证内容 |
|---|---:|---:|---:|---|
| [Nokia C041](https://nokiatech.github.io/heif/content/conformance/C041.heic) | 8 | 9 / 9 | 8 | 原版多交付首个仅用于预测的样本 |
| [gen2brain anim](https://github.com/gen2brain/heic/blob/282fe85b769a038f9cbebfe9311abf90f782fa06/testdata/anim.heic) | 17 | 17 / 17 | 17 | 颜色和独立 Alpha 轨，每帧 80 ms |
| closed | 12 | 10 / 12 | 10 | 闭合 GOP，原版缺显示帧 7、11 |
| open | 12 | 11 / 12 | 11 | CRA 后有 RASL，原版缺显示帧 11 |
| radl | 12 | 10 / 12 | 10 | IDR 后有 RADL，原版缺显示帧 4、11 |
| variable | 12 | 11 / 12 | 11 | `stts` 固定 100，实际交替显示 110 和 90 刻度 |
| cuts | 10 | 11 / 12 | 9 | 帧内剪辑、空白、回跳和单独截取 CRA |
| false-sync | 12 | 11 / 12 | 11 | 样本 10 的错误同步声明影响 2 个位置，均回退到样本 5 |
| three-track | 12 | 11 / 12 | 11 | 三条轨有不同的解码顺序和时基 |
| three-cuts | 11 | 11 / 12 | 10 | 变帧率三轨剪辑，原版仍按未剪辑的时长交付 |

表中编号从 0 开始。未单列的合成流均缺最后一幅源画面。`cuts` 和 `three-cuts` 先将原版交付的画面对应到源图，再比较剪辑选择的内容。深度独立核对无损源与 FFmpeg，不计为原版 Alpha。FFmpeg 7.1.5 使用原生 `hevc` 解码。完整流直接核对封装后的帧和时间戳。对多段裁剪，使用独立解码的源平面与各显示区间、剪辑区间的交集推导预期结果，不依赖解复用器重建部分帧的行为。

## 时间与边界

- [样本索引](../crates/heif-core/src/sequence/composition.rs)始终按解码顺序保留字节。`SequenceSample.dts`、`decode_duration` 来自 `stts`。`composition_time` 返回加上 `ctts` 偏移的原始显示时间，v0 为无符号，v1 为有符号。`pts` 从首个可见时间起算，`duration` 取相邻显示时间之差，末帧以媒体时长收尾。`cslg` 用于检查偏移范围及已知的起止时间，不重复叠加缓冲偏移。
- [编辑列表](../crates/heif-core/src/sequence/edits.rs)按显示区间裁剪。`frame_timing` 和 `frame_at_pts` 使用编辑后的单轮时间。`sample_index` 仍指向原始压缩样本。`sample_end` 给出重建该段所需的物理输入上界。剪在 B 帧上时，提前解码的后续参考画面只做排空和样本编号校验。
- C041 的第一个 `ctts` v1 偏移为 `−2³¹`，按 [ISO/IEC 14496-15:2024 第 8.4.9 节](https://www.iso.org/standard/89118.html) 识别为非输出样本。原版的第 1 至 8 号图像与 Rust 和 FFmpeg 的 8 帧完全一致。编辑从媒体刻度 100 开始，电影时长 2,000 ms，实际可见 800 ms。Rust 保留其余 1,200 ms 为空白，落在该段的跳转返回错误。这个尾部空白规则限于单段、非重复、完整可见区间前有非输出样本的情况。
- [解码与跳转](../crates/heif-heic/src/sequence.rs)按显示时间找共同起点，各轨独立换算物理下标。`open` 的第 8 幅显示画面在物理样本 5。定位显示帧 5 至 7 需从上一组重建。定位 8 至 11 时从 5 开始，跳过需要旧参考的 RASL。`radl` 则解码并校验可独立重建的 RADL。解码器实际返回的每幅图都要匹配输入样本标签，时间表与码流矛盾时拒绝输出。
- 公开 `anim.heic` 的 17 帧共 382,976 个 Alpha 值，全部为 255。它验证了轨道绑定与时序。自制流分别改变三个平面的值，Alpha 覆盖 0 至 255，深度随时间递减。三轨分别有每秒 1,200、2,400、600 个刻度，颜色轨的样本 5 与两条辅助轨的样本 8 同时起播。尚未找到可复核的公开 HEIC 深度动画。

本组验证非分片、单一 `hvc1` 描述、每个样本一幅图像的等速播放。[P10.12](sequence-timeline.zh-CN.md) 另验变速及多个独立描述。拒绝重复显示时间、不完整的偏移表、矛盾的 `cslg`。中间插入的非输出样本见 [P10.23](sequence-remux.zh-CN.md)。带前导画面的中途起点要求前导样本连续且不超过 32 个，无法确认时尝试更早的同步点。AVIF 的独立 `ctts`、变速、非整数媒体刻度剪辑、跨描述切换另行跟踪。HEIC 闭合 GOP 的 B 帧写入见 [P10.9](sequence-composition.zh-CN.md)。全帧内和低延迟写入见 [P10.8 动画编码](sequence-encode.zh-CN.md)。

## 复跑

沿用 [P10.6 的依赖与环境](heic-seek.zh-CN.md#复跑)，需要支持 libx265、B 帧和 `radl` 的 FFmpeg。首次加 `--download`，两份公开输入按字节数和 SHA-256 校验，仅放在本地。合成流在临时目录内生成。CSV 记录输入上界、DTS、原始 CTS、编辑后 PTS、时长、同步点、原版对应帧和原生平面摘要。`libheif_index=missing` 表示该位置没有直接对照帧。

```sh
bash benchmarks/heic-public/build.sh
python3 benchmarks/heic-public/reorder.py --download --check
cargo test --locked -p heif-heic --test sequence
```

两份新增文件单独统计。[106 份公开 HEIC 输入](heic-public.csv)和 [251 条官方 AVIF 路径](avif-official.csv)维持原清单和逐行结果。既有 [550 个 HEIC 跳转位置](heic-seek.csv)、[36 个三轨位置](heic-seek-aux.csv)及 [330 个 AVIF 跳转位置](avif-seek.csv)也单独回归。
