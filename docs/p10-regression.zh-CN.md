# P10.27　HEIC 与 AVIF 全阶段回归

> 本文保留 P10.27 的构建结果。[P11.0–1](decoder-backends.zh-CN.md) 在独立构建中启用了 FFmpeg 插件，通过了此前跳过的排空测试，并补齐了变帧率跨块的 RGB 断言。最新移植状态见[兼容性矩阵](compatibility.zh-CN.md)。

对照 [libheif 1.23.7](https://github.com/strukturag/libheif/tree/v1.23.7)，以 [P10.26](https://github.com/lgdu/libheif-rs/tree/116339a155ded58f26a54dd9caa13080ef6d34a4) 的实现为起点。**357 条公开路径没有新增回归。** [50 张结果表](p10-regression.csv)共 4,085 行，其中原有 48 张与 P10.26 逐字节相同。本轮将此前单独保存的 8 条透明 HDR 核验结果纳入版本管理，另补 19 个原版区域与注释用例。

结果表包括帧、跳转位置、文件、配置、负例和跳过项。同一文件可以产生多行。表与基线相同只说明结果可复现。是否互读成功，需要看每一列对照的是像素、时间、样本还是播放器输出。

[兼容性矩阵](compatibility.zh-CN.md) · [上游根用例](compatibility/test-cases.csv) · [分支与参数](compatibility/test-details.csv) · [P11 开发计划](p11-plan.zh-CN.md)

## 公开原件

| 输入 | 本轮结果 | 口径 |
|---|---|---|
| [106 条 HEIC 集合路径](heic-public.csv) | 101 份静图 × 2 种输出全部一致。另有 1 份动画的默认主图一致，1 份 AVIF 仅原版通用入口读取，2 份损坏文件及 1 份改扩展名的 JPEG 双方拒读 | 207 行，静图比 8 位与宽通道输出，透明度用兼容策略。Rust 另核对 1 和 4 线程 |
| [251 条 AVIF 官方路径](avif-official.csv) | 主图 247 份一致、1 份仅 Rust 可读、3 份双方拒读。另测 15 份增益图候选，11 份增益平面和合成均一致，4 份两端均拒读 | 242 份不同内容，按路径保留重复文件。主图、增益平面和合成共 281 行 |
| [异位深 Alpha](avif-alpha-precision.csv)和[透明 HDR](p10-transparent.csv) | 19 项原版兼容结果、RGB 和精度公式匹配。4 份透明 HDR 的单线程与四线程 RGBA16 摘要分别一致 | 使用上述 AVIF 集合的子集。默认保留 Alpha 原始精度 |
| [额外播放器原件](../benchmarks/sequence/player-samples.csv) | 6 份 HEIC、6 份 AVIF，含 9 份双轨。标准读取完整交付 11 份，1 份走旧式透明轨兼容入口 | 与前述清单有重合，额外跳转样本、播放器文件及本地合成文件均不计入 357 |

AVIF 的 4 个例外均有固定输入。[Xiph 的多层文件](avif-alpha.zh-CN.md)由 Rust 选择操作点读取。截断 AV1 码流和混合采样的网格仍拒读。Android 版 Chimera 缺少 `pitm`，默认主图入口保持拒读，Rust 显式轨道入口可以取得 95 帧。两版压缩样本核对一致后，原版逐帧对照使用 Netflix 文件。对照表的 `no-pitm` 保留原文件状态。Netflix 版 Chimera 在 Rust、原版和 libavif 之间逐帧核对。

## 逐阶段核验

| 阶段 | 证据与结论 |
|---|---|
| P10.1–4 | [11 条 AVIF 轨道](avif-tracks.csv)共 [314 帧](avif-sequence.csv)，含负例有效首帧。[330 个跳转目标](avif-seek.csv)中 328 个直接匹配，1 个回退到较早同步点，1 个按预期缺 Alpha。[11 次延迟输出](avif-delay.csv)及 [9 组编辑](avif-edits.csv)重跑。 |
| P10.5–7 | [HEIC 24 帧](heic-sequence.csv)的像素和时长与原版、FFmpeg 一致。[550 个跳转位置](heic-seek.csv)、[36 个辅助轨位置](heic-seek-aux.csv)和 [118 个重排位置](heic-reorder.csv)重跑。原版在部分重排流中提前结束。 |
| P10.8–10 | [96 份双向互读](sequence-encode.csv)、[3 段重编码](sequence-reencode.csv)和[另加封面](sequence-public-cover.csv)时间一致。另验 [96 组 B 帧与封面](sequence-composition.csv)、[48 组 GOP](sequence-gops.csv)、[80 组开放或闭合 GOP](sequence-open-gop.csv)和 [45 组分层边界](sequence-pyramid-limits.csv)。 |
| P10.11–13 | [166 份辅助轨文件](sequence-auxiliary.csv)中 160 份直接互读，6 份改标签对照另计。核对 [144 份编辑时间轴](sequence-timeline.csv)与 [54 份轨道目录、引用和样本](sequence-tracks.csv)。 |
| P10.14–15 | [126 组重排、倒放和描述切换](sequence-dynamic.csv)原版原始包均一致，解码另计。[19 条公开路径](sequence-dynamic-public.csv)保留一个缺失 Alpha 的终止状态。[144 份多静图与深度文件](sequence-depth.csv)及 [2 份公开深度图](sequence-depth-public.csv)逐平面核对。 |
| P10.16–17 | [228 组区域与蒙版](regions.csv)的原始几何和兼容坐标全部吻合。[40 份注释](annotations.csv)核对文本、TAI、GIMI、OMAF、附加信息及原生像素。 |
| P10.18–20 | [45 条播放器记录](sequence-players.csv)、[78 个旧式及标准辅助轨帧](sequence-legacy-alpha.csv)与 [6 个识别对照](sequence-legacy-controls.csv)。另测 [58 份导出](sequence-export.csv)和 [16 份显式透明合成](sequence-export-alpha.csv)。 |
| P10.21–23 | [32 份联合导出](sequence-joint.csv)、[10 份预览](sequence-preview.csv)与 [2 份公开预览](sequence-preview-public.csv)。[44 份音频剪辑](sequence-audio.csv)的有效区间与平面均符合预期。[6 份变帧率](sequence-vfr.csv)、[12 条 RGB 时长](sequence-vfr-rgb.csv)和 [24 份重封装或无损导出](sequence-remux.csv)分开核验。 |
| P10.24–25 | [24 组动态标定](sequence-calibration.csv)与 [144 份相机变换](camera-projection.csv)核对原始位姿和旋转。另用原版实验构建复核相机接口。[104 组注释更新](annotation-updates.csv)按支持程度分列，[12 份公开动画](annotation-public.csv)改写前后 460 个样本与时间保持一致。 |
| P10.26–27 | [30 组版本复制](sequence-option-copy.csv)相同。[156 份常规文件](sequence-profiles.csv)两端读取一致。[6 份重排变帧率](sequence-reordered-vfr.csv)单列。核对原版 [45 个序列及关联用例](sequence-upstream.csv)与 [19 个区域和注释用例](sequence-upstream-additional.csv)。 |

## 仍需处理的差异

| 范围 | 观察 | 后续处理 |
|---|---|---|
| HEIC 重排与时长 | 96 份 B 帧及封面中，反向读取有 6 份原版写出重复 CTS。另测 6 份变帧率，原版写的 3 份像素正确、逐帧时长错配，Rust 拒绝冲突顺序。80 份 GOP 对照，Rust 与 FFmpeg 全部正确，原版读取 40 份分层 B 帧时少帧。 | 保留严格校验，测试不同插件版本的延迟与末帧排空。需要原版完整读取时用平坦 GOP。 |
| 时间轴与跨格式 | 144 份关闭编辑列表均一致。按编辑列表直接播放，原版与 FFmpeg 各仅 12 份无剪辑对照完整吻合。另将连续编辑展开，84/84 份两端正确。126 份动态描述中原版像素 24 份一致、时长 60 份一致，两列分别统计。 | 兼容导出优先展开可表示的连续时间轴。保留空白、非零起点、跨格式切换和非输出标记的独立测试。24 份重封装测试中原版有 8 份多出画面。 |
| 透明、深度与坐标 | 100 份带预乘引用的文件，原版逐帧标志均为假。72 组非线性模型未由原版返回。228 组区域中默认像素映射有 108 组四分之一转差异。144 份相机变换中 132 份原版显示矩阵与完整像素映射不同。 | 预乘和深度保留轨道引用，旧式 Alpha 按显式条件启用。保留独立几何公式、原版兼容入口与真实相机交叉验证。原版公开接口还不能直接创建深度轨。 |
| 播放器与声音 | 58 份导出中 Rust 全部符合预期，原版颜色 30 份一致，20 份帧数差异，8 份未报告空白。FFmpeg 颜色 50 份一致，GStreamer 自动识别 29 份，Chromium 画布 20 份一致。44 份音频原版均未枚举，FFmpeg 有 28 份尾部差异。 | 实际交付的 PCM 和可听区间分别核对。继续验收 GStreamer 排空和逐帧时长、分轨合成及其他系统播放器。HDR 预览、变速音频待开发。 |
| 写入与资源预算 | 78 对常规文件中，有限范围和最近邻转换使 12 对像素不同，另 1 对 HEIC 同步点不同。4 份压缩内联蒙版在原版为空区域。 | 对齐 RGB 中转、逐帧 ICC、告警、单色边缘及有损参数。补上下文累计内存预算，特别是保留文本的生命周期。 |

仍缺相机原生的中间空白段、多描述切换及更多外部设备注释样本。受控改写只能验证对应逻辑，不能为这些设备背书。上述差异按各自表格的输入统计，有重叠，不能相加为失败文件数。


## 兼容性矩阵复核

原版使用独立测试构建执行 26 个 Catch2 程序。按源码位置与名称筛出 64 个根用例，62 个通过，FFmpeg 解码插件排空和 vvdec 32 线程两项跳过。新增的 19 个来自 `region`、`tai`、`text`、`text_internal`、`omaf_boxes` 和 `omaf`，原版全部通过。**原版执行**与**Rust 移植**分列，JUnit 断言条数不参与计数。

| Rust 范围 | 完整移植 | 部分移植 | 未移植 |
|---|---:|---:|---:|
| P10 的 59 个根用例 | 26 | 31 | 2 |
| 同批对照的 5 个 P11 根用例 | 0 | 0 | 5 |
| P10 的 14 条子分支，另计 | 7 | 4 | 3 |

- P10 未移植的两个根用例分别是 [FFmpeg 插件排空](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vfr_durations.cc#L240)和[保留文本的累计内存预算](https://github.com/strukturag/libheif/blob/v1.23.7/tests/text_internal.cc#L36)。后者原版已通过。P11 另有 JPEG 两项、非压缩两项和 VVC 一项。
- 复核了此前均标为未移植的 14 条分支。`sdtp` 限额 3 条、同位深 2 条、非视觉描述 2 条已有对应断言。混合位深错误子码和 AV1 变帧率 RGB 组合共 4 条仅部分覆盖。FFmpeg 的 3 条分支仍待接入插件后验证。
- [15 项 P10 功能](compatibility/features.csv)中 5 项已验证、8 项局部验证、2 项差异复现，后两项是 HEIC B 帧写入与区域几何。与 P10 关联的 149 条 C 接口和 75 条类型仍待 P12，Rust 读写可用不代表可替换 C 动态库。
- 下一步按 [P11 计划](p11-plan.zh-CN.md)先固定后端选择规则，优先恢复 AV1 和 HEVC 的 FFmpeg 排空测试，随后接入 JPEG 和多分量非压缩读写。P10 剩余差异继续单列跟踪。

## 复跑

本轮为 Linux x86-64 功能对照，使用 libheif 1.23.7、libde265 1.1.3、dav1d 1.5.1、x265 4.1、libaom 3.12.1、FFmpeg 7.1.5、GStreamer 1.26.2 和 Chromium 156。播放结果可能受播放器和插件版本影响。工作区常规测试 789 项通过，30 项默认忽略，其中另选 24 项 libheif 测试均通过。本轮不计时，不设编码性能门槛。

1. 先按[公开 HEIC](heic-public.zh-CN.md)、[额外跳转样本](heic-seek.zh-CN.md)、[官方 AVIF 与 libavif 源码包](../benchmarks/avif-gain/README.md)和[播放器样本](sequence-players.zh-CN.md)准备本地缓存及依赖。使用对应清单校验文件。安装 GStreamer 的 Python 绑定、FFplay、Chromium 等[播放器工具](sequence-export.zh-CN.md)。透明 HDR 沿用 x86-64 的 CPU 0、1、3、4 亲和性。
2. 按 [AVIF 构建说明](../benchmarks/avif-gain/README.md#build-and-run)设置 `GAIN_WORK`、`UPSTREAM` 及动态库路径。按[注释测试说明](annotations.zh-CN.md#复跑)额外构建开启非压缩、zlib 和 Brotli 的原版及工作进程。原版 Catch2 测试在独立目录构建，使用匹配版本的 Catch2 依赖。
3. 从仓库根目录运行以下命令。脚本默认使用各专项的标准缓存目录，支持 `AVIF_DATA`、`AVIF_ARCHIVE`、`HEIC_DATA`、`HEIC_SEEK_DATA`、`PLAYER_DATA`、`COMPONENT_WORK`、`SEQUENCE_WORK`、`SEQUENCE_TESTS` 和 `PREVIEW` 覆盖。结果目录必须不存在。只需复核已有结果时可单独执行最后一条命令。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/heic-public/build.sh
bash benchmarks/avif-gain/build.sh
bash benchmarks/avif-gain/build-official.sh
bash benchmarks/sequence/build.sh
cargo build --release --locked -p heif-sequence --example alpha_playback
bash benchmarks/sequence/regression.sh target/p10-replay
python3 benchmarks/sequence/regression.py --results target/p10-replay --check
```

[完整脚本](../benchmarks/sequence/regression.sh)顺序执行各专项，含 `P10_EXTENDED=1` 的原版测试。此次在独立目录分组执行同一批检查，额外使用实验构建复核相机接口。汇总器核对两份路径清单、每个 CSV 的原始字节、行数和 SHA-256，拒绝直接拿仓库基线文件作为输入。核验数据只包含清单和结果，媒体文件留在本地。

```bash
bash benchmarks/sequence/check-camera-experimental.sh
cargo test --workspace --all-features --locked
LD_LIBRARY_PATH="$PWD/target/libheif-bench/install/lib:$LD_LIBRARY_PATH" \
  cargo test --workspace --all-features --locked -- --ignored libheif
python3 -m unittest discover -s benchmarks/sequence
python3 tools/compatibility/matrix.py --check --library target/libheif-bench/install/lib/libheif.so
python3 -m unittest discover -s tools/compatibility
```
