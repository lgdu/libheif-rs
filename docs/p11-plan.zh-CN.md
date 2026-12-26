# P11　其他格式与编解码后端

接续 [P10.27 回归](p10-regression.zh-CN.md)。以下是开发顺序和验收条件。以 libheif 1.23.7 为准，已有的 dav1d、libde265、libaom 编码、x265 和蒙版读写继续回归。先补阻塞序列互读的后端，再扩展格式。编码只验功能、质量和大小，速度及峰值内存留给编码专项。

## 范围

[功能表](compatibility/features.csv)列出 9 项，[后端表](compatibility/codecs.csv)按格式、方向和后端拆为 25 项，解码 15 项，编码 10 项。25 个组合均有部分实现和局部验证。仍需逐项确认参数、像素布局、运行平台和失败行为。另有 [68 个配置项](compatibility/config.csv)、[44 个测试目标](compatibility/test-targets.csv)、[211 个根用例](compatibility/test-cases.csv)和 [81 条参数或分支](compatibility/test-details.csv)。这些数字按各表的 P11 标签独立统计，分支不重复计为用例。39 条 [C 接口](compatibility/api.csv)和 36 条[类型](compatibility/types.csv)先对齐 Rust 语义，再由 P12 验收 C ABI。

## P11.0　后端选择规则和对照环境

[P11.0–1 实测](decoder-backends.zh-CN.md)已完成解码选择、独立功能开关、不可用错误和分离的原版插件环境。3 个组合通过 114 组对照和 46 组公开动画回放。解码时按轨道和图像校验位深及采样。独立透明图、HDR 与 AV1 空间层还需扩展。统一编码能力查询、动态装载及发布许可审核留待后续。

以下规则继续用于后续批次。

1. 从现有 HEIC、AVIF 读写入口提取编解码能力清单，按格式、方向、位深、色度和单图或序列选择。保留当前默认值。显式选定的后端不可用时返回可区分的错误，记录实际选择和版本。为可选原生依赖提供独立的 Cargo feature，核实分发许可及专利条件。
2. 建立最小对照构建和按需启用的插件构建，分别记录构建开关、库版本、实际可用的编解码器和测试跳过原因。保留 1.23.7 的默认对照结果。使用外部 ffmpeg 命令的测试无法覆盖 libheif 的 FFmpeg 插件。
3. 用原有单图、重排、辅助轨和变帧率样本验证默认选择不变。对显式选择、未编译、格式不支持、截断输入、无输出、排空、循环重建和描述切换分别建测试。记录逐帧时间、原生平面、色彩信息和结束状态。

## 实施顺序

| 批次 | 后端数 | 范围与完成条件 |
|---|---:|---|
| P11.1 | 3 | [已接入](decoder-backends.zh-CN.md) AVIF 的 libaom 与 AVIF、HEIC 的 FFmpeg 解码，验证短流、延迟输出、多描述和第二轮播放。下一步补齐[多层 AVIF 等静图差异](decoder-differences.csv)。 |
| P11.2 | 3 | [已接入](jpeg.zh-CN.md) libjpeg-turbo 读写和 FFmpeg 解码。覆盖 `jpeg` 主图、`mjpg` 轨、灰度与彩色、共享表、变尺寸、多轮跳转和 HEVC 往返切换。OPPO 私有 JPEG 增益图另保留回归。 |
| P11.3 | 2 | [已接入](uncompressed.zh-CN.md) `unci` 和 `uncv` 读写，验证五种交错、多分量、静图通用压缩、奇数高度 4:2:0 和分块偏移。后续补多 Y 交错、复杂块布局、传感器属性及增量写块。 |
| P11.4 | 6 | [已接入](jpeg2000.zh-CN.md) OpenJPEG、OpenJPH 和 FFmpeg 的 JPEG 2000 与 HTJ2K 静图及动画。保留原版多帧复用差异，拒绝无法核实的可逆 HT 重建。待补 RGB 变换、索引色渲染、派生图与跨版本验证。 |
| P11.5 | 3 | [已接入](avc.zh-CN.md) AVC 的 OpenH264 和 FFmpeg 解码、x264 编码。验证 1/2/4 字节前缀、IDR 回退、变时长 B 帧、排空、循环、随机跳转和混合轨。需补跨版本重建验证、派生图和辅助轨。 |
| P11.6 | 4 | [已接入](vvc.zh-CN.md) VVC 的 vvdec 和 FFmpeg 解码、uvg266 和 VVenC 编码。[86 组互读](vvc-interop.csv)核对 480 帧和 880 次跳转。已记录[异常变速剪辑](vvc-reorder.csv)及[无损标志](vvc-lossless.csv)差异。后续扩展多层、子图及辅助轨。 |
| P11.7 | 3 | [已接入](alt-encoders.zh-CN.md) AVIF 的 rav1e、SVT-AV1 与 HEIC 的 Kvazaar。[双向互读](alt-interop.csv)通过 698 帧与 1,280 次跳转。参数对照见 [P11.11–12](backend-parameters.zh-CN.md)。后续补更多高层入口与版本复测。 |
| P11.8 | 1 | [已接入](webcodecs.zh-CN.md) 浏览器 WebCodecs 的 HEIC 解码。Firefox 启用 H.265 后按三种加速偏好各解出 56 帧。[公开集](web-playback.csv)有 39 份静图和 1 份动画出帧，8 份单色图仅能力查询成功。 |

## P11.9　非压缩用例复核

本批沿用 P11.3 的两个内建后端。[34 个上游目标](uncompressed-suites.csv)覆盖 147 个根用例和 62 条分支，均有 Rust 侧检查。[原版对照](uncompressed.zh-CN.md)区分同文件解码、独立像素编码和原版已知偏差。基础分量、混合精度、分块组装和 Grid 解码仍有适用范围限制。

## P11.10　编解码器上游用例复核

[8 个测试目标](codec-tests.zh-CN.md)共 60 个根用例、17 条参数或分支，原版执行 73 条记录、702 次断言，无跳过。补齐 FFmpeg 位深、流内尺寸检查、JPEG 2000、HTJ2K、AVC 的 48 个根用例，其中 45 个归 P11，3 个归 P6。12 对独立编码的[静图](codec-cross-read.csv)压缩数据与解码平面相同。

按矩阵各行的阶段标签分别计数，P11 的 44 个测试目标、211 个根用例和 81 条分支已全部移植并验证。上游用例仅覆盖部分功能。25 个编解码组合仍为部分实现。

## P11.11–12　后端配置与参数语义

[配置对照](backend-parameters.zh-CN.md)复核 17 个构建开关、8 个运行时字段及 43 个参数入口。原 17 个未实现项中 15 个已验证，`x264:*` 部分实现，`svt.chroma` 上游停用。P11.12 将 rav1e 和 OpenJPEG 的 `chroma`、非压缩 `interleave` 三项从部分实现转为已验证。现有 68 项中 **49 项已实现、18 项部分实现、1 项上游停用**。

- [常规插件](backend-values.csv)、[SVT 4.3](svt4-values.csv) 与 [OpenJPH 条件构建](openjph-extended-values.csv) 合计 445 次双边参数读写一致。含非压缩插件声明默认值但拒绝通用读写的行为。[非压缩参数](unci-copy.csv)覆盖 27 组复制与初始化，另有 [20 组互读和 3 组拒绝](unci-options.csv)。
- [AV1 实编码](av1-encoded-parameters.csv) 23 组主项码流和像素一致。[338 组色度转换](encoder-chroma.csv)中 296 组完全一致，42 组单独核验原版未写入的右下角色度。保留默认 RGB 往返和仅首选算法两种选择。
- [x264 透传](x264-parameters.csv)核对 42 组切片相同和 12 组共同拒绝，保留两组隔行差异。[构建检查](backend-builds.csv)复核最小、默认、显式和缺依赖场景。原版 CMake 提供四种链接计划，另用七套已构建原版库验证插件。Cargo 缺少显式依赖时拒绝构建。17 个开关的部署语义仍标部分实现。

## 后续计划

1. [P12 C 接口和绑定](c-api.zh-CN.md)已在 Linux x86-64 上对齐原版 466 个公开符号。逐项验证状态见[公开接口表](compatibility/api.csv)。
2. [P12.3](c-stream.csv) 已对照两版回调输入、资源限制、警告和嵌套 Grid 进度。[P12.4](c-catalog.csv) 已对照图像关系和元数据读取。[P12.5](c-encode.csv)已接入 x265 和 libaom 静图编码及文件和回调写出。[P12.6](c-author.csv)已对照静图关系、元数据和属性写入，[P12.7](c-derived.csv)补充 Grid、叠加图、身份派生图和增益图封装。[P12.8](c-display.csv)覆盖区域操作、静态 HDR 和品牌配置。后续范围见[路线图](roadmap.zh-CN.md)。
3. 原版 libaom [动态插件互读](c-plugins.csv)通过。P13 继续复核默认后端、缺库诊断和其他平台的动态加载。构建可用性与实际图像互读分开计。
4. **P11 持续跟踪。** 在逐行契约之外单独评估 x264 隔行输入与输出。`svt.chroma` 等上游恢复后再验收。继续跟踪单色 HEVC 浏览器出帧、原生 YUV 表面、复杂派生图和跨平台差异。

## 优先恢复的上游用例

以下 6 项已出现在 [P10 对照表](sequence-upstream.csv)。FFmpeg 一项归 P10，另 5 项归 P11，均保留原有归属。上游源码行号固定到 v1.23.7。

| 交付批次 | 上游根用例 | P10.27 原版结果 | 验证进度与所需证据 |
|---|---|---|---|
| P11.1 | [sequence_vfr_durations L240](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vfr_durations.cc#L240) | 跳过 | 扩展构建已通过。覆盖 L242、259、262，以及 L219 相关的同描述与换描述、1 或 2 轮组合 |
| P11.2 | [sequence_no_decoder_output L321、345](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_no_decoder_output.cc#L321) | 2 项通过 | [已对照](jpeg-budget.csv) JPEG 无输出只提交 1 包。切换前 10 个未出图的 HEVC 包不占用该额度。 |
| P11.3 | [odd_chroma L309](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_sequence_odd_chroma.cc#L309)、[tiles L337](https://github.com/strukturag/libheif/blob/v1.23.7/tests/uncompressed_sequence_tiles.cc#L337) | 2 项通过 | [已对照](uncompressed-interop.csv) 128×129 色度末行和 RGBA8 尺寸、四块 RGB 数据和单次字节访问。 |
| P11.6 | [sequence_vvc_decoder_latency L126](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vvc_decoder_latency.cc#L126) | 跳过 | [扩展构建](vvc-upstream.csv)实际加载 vvdec，以 [32 线程](vvc-latency.csv)核对 48 帧、末帧与结束状态。 |

## 每批交付

- 同一份输入由原版和 Rust 分别读取，编码端做双向互读。无损比原生分量，有损记录重建误差、文件大小和设置。保留无法解码、超出资源限制和未启用后端的负例。
- 每批重跑 106 条公开 HEIC 集合路径和 251 条官方 AVIF 路径。新增样本另建带来源和摘要的清单。对现有差异的任何变化单独解释，默认路径沿用 [P10 回归清单](p10-regression.csv)。
- 更新对应的功能、配置、后端、用例和分支，给出可运行的验证入口。只在 Rust 逐项满足相同断言后标记已移植。原版跳过、平台不支持及缺少实拍样本分别保留。
