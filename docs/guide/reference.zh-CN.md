# 功能与验证记录

[中文首页](../../README.zh-CN.md) · [使用指南](README.md) · [兼容性矩阵](../compatibility.zh-CN.md) · [开发计划](../roadmap.zh-CN.md)

[0.3.0 候选版对照](../p23.zh-CN.md) · [当前功能复核](../feature-audit.zh-CN.md) · [逐项证据 CSV](../feature-audit.csv) · [P23 历史复核](../p23/review.csv) · [升级说明](../upgrading-0.3.md) · [移动端验证范围](../p23/mobile.csv)

[静图与透明度](#静图与透明度) · [动画与音轨](#动画与音轨) · [编解码器](#编解码器) · [兼容性与性能](#兼容性与性能) · [历次验收](#历次验收)

## 静图与透明度

Rust 已实现主图定位、连续码流借用、分段数据拼接，以及 [HEIC 解码](../heic-decode.zh-CN.md)、[AVIF 解码](../avif-decode.zh-CN.md)、[HEIC 编码](../heic-encode.zh-CN.md)和 [AVIF 编码](../avif-encode.zh-CN.md)。[P6 第一批](../p6.zh-CN.md)新增 AVIF 10 位 4:2:0 和 8 位 4:4:4 解码、原生平面输出及 HEIC 小图对齐。[第二批](../p6-depth.zh-CN.md)支持 HEIC 10 位 4:2:0 和 AVIF 10 位 4:4:4，另测 AVIF 8 位 4:4:4 噪声图的尾延迟。[第三批](../p6-planes.zh-CN.md)新增两种格式的单色与 4:2:2 解码，分别测试连续平面和借用视图。[第四批](../p6-encode.zh-CN.md)新增两种格式的 10 位 4:2:0 编码、原生平面及 RGB8 无损编码和 HEIC 4:4:4 解码。[第五批](../p6-native.zh-CN.md)新增 8/10 位单色、4:2:2 和原生 YUV 4:4:4 有损及无损编码，单独测量 HEIC 4:4:4 解码。[第六批](../p6-buffers.zh-CN.md)支持 HEIC 原地补边编码和两种格式的预分配连续平面解码，单列调用方缓冲区成本。[第七批](../p6-12bit.zh-CN.md)支持 HEIC 和 AVIF 的 12 位解码，分别测量 RGB8、独立平面、复用平面与借用行。[第八、九批](../p6-encode12-wide.zh-CN.md)验证 12 位编码和宽通道解码。[像素操作和 P7](../p6-pixels-p7.zh-CN.md)支持重采样、缩放、行步长、双图集合、缩略图和带 Alpha 的 RGBA8。[P7 第二批](../p7-alpha.zh-CN.md)新增高位深 Alpha、独立质量、宽 RGBA 和双缓冲复用，分开测量透明图的编解码性能。[P7 第三批](../p7-collections.zh-CN.md)支持把多张同布局的标准独立单图合并为集合并指定主图。[P7 第四批](../p7-relationships.zh-CN.md)支持混合采样和位深，追加、替换图片，编辑多缩略图、Alpha 和深度图关系，按 ID 解码并过滤辅助图。集合索引 16 项全部达到双目标。优化[高位深独立平面解码](../owned-alpha.zh-CN.md)后，按[排除最终输出的工作峰值](../working-memory.zh-CN.md)进行[透明图全量复测](../alpha-full.zh-CN.md)。136 项内存全部达标，132 项同时达到耗时目标，剩余 4 项均为 HEIC 10 位复用平面解码。另测的 10 项 RGB8 全部达到双目标。

[异位深 Alpha 和预乘转换](../alpha-depth.zh-CN.md)说明交错输出的默认保真策略、原版兼容模式和预乘 HDR 的参考验证。

[多层辅助图和跨色域合成](../auxiliary-graphs.zh-CN.md)给出 Grid 和 iden 直接封装到叠加图的示例，说明独立 Alpha 和增益图的多层结构、有序裁剪及线性 RGBA16 输出。

[方向与多层派生图](../direction-derived.zh-CN.md)包含独立 HEIC 和 AVIF 的 Exif 方向写入、按顺序裁剪、嵌套主图上的独立 Alpha 与 ISO 增益图，以及二至三层叠加图。

[HEIC 与 AVIF 叠加图](../overlay.zh-CN.md)支持带符号偏移、重复放置、图层裁边和透明合成。`mux_overlay` 可以直接封装已有压缩数据。默认输出与原版一致的实色画布，`OverlayDecoder::compose` 保留透明度。参见 [144 份双向对照结果](../overlay.csv)。

[多层网格与身份派生图](../grid-derived.zh-CN.md)给出 HEIC 和 AVIF 按层读取、封装与变换的示例，以及 [84 组原版对照结果](../grid-derived.csv)。

[通用网格与随机访问](../grid.zh-CN.md)记录 HEIC、AVIF 双向回读与 11 份官方网格的逐块结果。[纯色与棋盘格合成](../background.zh-CN.md)对照原版 RGB 运算和公开解码路径。

[透明 HDR 与预乘增益图](../gain-alpha.zh-CN.md)说明两种格式的 ISO 编码、HEIC 的 Apple 与 ISO 解码、原版对照和 libavif 的同位深限制。

[文本、TAI、GIMI、OMAF 与逐样本附加信息](../annotations.zh-CN.md)支持静图注释、投影和按物理样本读写的时间戳及内容 ID。40 份 HEIC / AVIF 文件由 Rust 和原版分别读回，包含 4 份 Rust 交错写入的动画。

[压缩与派生蒙版、压缩文本和动画注释更新](../annotation-updates.zh-CN.md)支持跨 HEIC 和 AVIF 导入蒙版，按 ID 修改图注和逐样本信息。12 份公开动画的 460 个物理样本与时间均保持一致。

[区域与蒙版](../regions.zh-CN.md)覆盖五种几何、二值内联及引用蒙版。按像素映射坐标，也可选择 libheif 1.23.7 兼容计算。

## 动画与音轨

[序列配置与原版测试](../sequence-options.zh-CN.md)覆盖 v1–v3 的 8 个字段。30 组版本复制与原版一致。156 份常规文件的两端读取结果一致，写入端在有限范围、最近邻下采样和部分 HEIC 同步点上有差异。另测的 6 份 HEIC 重排变帧率文件单独列出。

[HEIC 和 AVIF 动画编码](../sequence-encode.zh-CN.md)支持变帧时长、独立 Alpha、全帧内或低延迟帧间编码与循环。[B 帧与独立封面](../sequence-composition.zh-CN.md)新增 96 份互读测试。原版完整读出 Rust 的 48 份动画，反向 42 份一致，6 份原版 HEIC 存在重复显示时间。84 份封面全部一致。3 段公开动画的 167 帧加封面后无损重编码，两端逐帧读回均与原始记录一致。[Rust 示例](animation.md#encode-a-heic-or-avif-animation)使用 `encode` 特性。

[多张静图与动画共存、深度标定和距离换算](../sequence-depth.zh-CN.md)覆盖 144 份双向互读文件。两端核对 432 张可见静图、288 张深度图和 864 帧动画。另用独立公式验证 2,160 个采样点。原版可读取动画标定的原始字节，载荷解释为本项目扩展。

[AV1 独立重排、倒放与跨编码切换](../sequence-dynamic.zh-CN.md)覆盖 126 份文件。`heif_sequence::SequenceDecoder` 可在独立同步点切换 AV1 和 HEVC，按当前样本的原生尺寸交付画面。FFmpeg 7.1.5 会跳过同轨中间的异编码段。

[外部播放对照](../sequence-players.zh-CN.md)覆盖 12 份公开动画和 28 份双轨重封装。FFplay 7.1.5 只播首轮，GStreamer 1.26.2 `playbin` 在这组文件中只播放 `vide`。显式写入两轮各 6 帧后，两个播放器都交付了 12 帧颜色。原版 libheif 1.23.7 对这组 `vide` 未返回 Alpha。Rust 默认拒读 1 份缺少辅助轨类型的旧式 AVIF。

对[旧式 AVIF 透明动画](../sequence-legacy-alpha.zh-CN.md)，可显式调用 `heif_avif::SequenceDecoder::with_legacy_alpha(&file, Default::default())`。两条 `pict` 轨的首样本必须分别与主图和明确标为 Alpha 的辅助图共享文件范围，仅有单色轨不足以判定透明度。Chromium 样本的 5 帧 Alpha 与 libavif 和 Chromium 一致，原版仅返回颜色。

[导出到外部播放器](../sequence-export.zh-CN.md)可在 HEIC 或 AVIF 轨道上调用 `track.export_for_player(Default::default())`，默认复制压缩样本并把有限循环展开为单轮 `pict`。面向 GStreamer `playbin` 可设 `PlayerExportOptions.handler` 为 `VisualHandler::Video`。无限循环必须指定播放上限。含空白或前导的剪辑需显式启用 `allow_edits`。播放器忽略编辑时可能显示隐藏帧。启用 `encode` 后，可用 `SequenceEncoder::export_lossless_for_player` 只写连续可见帧，保留原生 Alpha，文件可能明显增大。

[联合导出](../sequence-joint.zh-CN.md)还能保留深度、固定标定和本地 `mp4a` 音轨。音频按独立时钟播放一次。HEVC 的 B 帧保留解码顺序，独立 AV1 关键帧可按显示顺序重排，全程无需重编码。`heif_sequence::SequenceDecoder::into_rgba8` 自动合成直通 Alpha。播放器忽略辅助轨时，可用 [alpha_playback 示例](../../crates/heif-sequence/examples/alpha_playback.rs)调用 FFmpeg 生成只含画面的 PNG/MOV 或 APNG 预览。

[跨样本瓦片和变尺寸重排](../sequence-remux.zh-CN.md)可直接重封装。HEVC 非输出样本仍会参与预测。对忽略非输出标记的播放器，连续的画面及 Alpha 轨可用 `export_lossless_for_player` 只写可见帧，并保留每段原生尺寸。[逐文件结果](../sequence-remux.csv)

[音频剪辑与变帧率](../sequence-audio.zh-CN.md)支持编码器延迟、空白段、多个 `mp4a` 样本描述和变帧率预览。`SequenceMuxer::copy_audio_clip` 按已有播放时间截取音频，再导出时需启用 `allow_edits`。文件仍保留选区外的音频数据。解码器返回完整 PCM 时，可用 `SequenceMovie::audio_windows` 提取实际应播放的采样区间。

[HEIC 与 AVIF 多轨读写](../sequence-tracks.zh-CN.md)支持按 ID 选择图像序列或视频轨，查询和写入引用，读写带独立时钟的 URI 元数据。48 份双向互读和 6 份 FFmpeg 重封装共核对 504 帧、144 个元数据样本和 2,016 次定位。

[HEIC 与 AVIF 播放时间轴](../sequence-timeline.zh-CN.md)支持非整数媒体刻度、正向变速、定格、不完整末轮和同尺寸多样本描述切换。144 份文件的原始样本均与 libheif 和 FFmpeg 对照一致。两者直接播放复杂编辑时均有差异。换算帧时间请使用 `decoder.timescale()`。

[HEIC 和 AVIF 动画封面与辅助轨](../sequence-auxiliary.zh-CN.md)支持透明及派生图封面、预乘标记和独立深度轨。160 份直接互读文件的封面、1,440 帧像素和时长两端一致。原版读取预乘动画需查询 `prem` 轨道引用，直接写深度轨受公开 API 限制。

[HEIC 开放 GOP、分层 B 帧与 `ctts` v0](../sequence-open-gop.zh-CN.md)覆盖 80 份文件。Rust 和 FFmpeg 的 1,416 帧完整一致。原版读完 40 份非分层文件，读取 40 份分层文件时共缺 60 帧。面向 libheif 1.23.7 播放时建议关闭 B 金字塔，循环动画保留默认的 `ctts` v1。

[HEIC 动画逐帧对照](../heic-sequence.zh-CN.md)单独验证公开样本的 24 帧。Rust、libheif 和 FFmpeg 的压缩样本、帧时长和原生 YUV 均一致。[HEIC 随机跳转](../heic-seek.zh-CN.md)覆盖 8 份公开动画的 550 个位置，另用 3 份自制流核对颜色、Alpha、深度的共同起点与异常回退。

[HEIC 显示顺序与 B 帧](../heic-reorder.zh-CN.md)覆盖 2 份公开动画和 8 组合成流。118 个显示位置共 708 次跳转，均从目标帧核对到片尾。原版能交付的 108 个对应画面像素一致，另 10 个位置通过无损源平面和 FFmpeg 验证。

[AVIF 动画逐帧对照](../avif-sequence.zh-CN.md)覆盖 11 条动画路径的 314 帧，含 Alpha、深度、循环和跨样本图块。[随机跳转对照](../avif-seek.csv)另验帧号、时间戳、跨轨同步和异常回退。[编辑列表](../avif-edits.csv)覆盖裁剪、重排、空白和重复选段。[延迟回放](../avif-delay.csv)核对帧并行和末帧排空。[AVIF 官方样本回归](../avif-alpha.zh-CN.md)记录了 251 条样本路径的主图对照和 4 份透明 HDR 的兼容处理。[AVIF HDR 双平台复测](../avif-hdr.zh-CN.md)列出 68 项整体解码结果和 28 项单核分段计时。可在本地[生成交互报告](../../benchmarks/avif-gain/README.md#view-the-published-results-offline)。

## 编解码器

[P11.10 上游测试复核](../codec-tests.zh-CN.md)补齐 FFmpeg 位深、流内尺寸检查、JPEG 2000、HTJ2K 和 AVC。P11 的 211 个根用例和 81 条分支均有 Rust 验证。[12 对静图](../codec-cross-read.csv)的压缩数据和有效像素逐字节一致。16 位支持限 JPEG 2000 原生静图接口。各后端的功能限制见[兼容性矩阵](../compatibility.zh-CN.md)。

[P11.11–12 后端参数](../backend-parameters.zh-CN.md)对照 libheif 1.23.7 的 68 个配置项，49 项已验证，18 项部分实现，1 项上游停用。三种构建共 445 次双边参数读写一致。[AV1 实编码](../av1-encoded-parameters.csv) 23 组码流和像素一致。SVT-AV1 4.3 验证了逐像素无损。两种 VVC 编码器的无损请求仍需区分实际效果。

编码前的 4:2:0 ↔ 4:2:2 转换默认匹配原版，调用 `set_only_use_preferred_chroma_algorithm(true)` 可保留 Y 平面。[338 组对照](../encoder-chroma.csv)中 296 组码流和像素一致，另 42 组补全原版遗漏的右下角色度。[x264](../x264-parameters.csv) 限逐行输出。[17 个构建开关](../backend-builds.csv)列明默认值、依赖与装载差异。

[P11.8 浏览器 HEIC 解码](../webcodecs.zh-CN.md)通过 WebAssembly 解析主图和动画。Firefox 153 开启 H.265 后，三种加速偏好各解出 56 帧。[公开集](../web-public.csv)有 48 份能解封装，[实际出帧](../web-playback.csv)的 39 份静图与上游插件 JS 输出一致，动画完整输出 24 帧。另有 8 份单色图通过查询后解码失败。本机默认 Firefox 和 Chromium 不支持 HEVC。

[P11.7 可选编码器](../alt-encoders.zh-CN.md)接入 AVIF 的 rav1e、SVT-AV1 和 HEIC 的 Kvazaar。[122 份文件](../alt-interop.csv)双向互读，698 帧的原生像素与时长一致，1,280 次跳转通过。另列[画质和大小](../alt-encoding.csv)与[无损请求](../alt-lossless.csv)差异。

[P11.6 VVC](../vvc.zh-CN.md)接入 vvdec、FFmpeg 解码与 VVenC、uvg266 编码。[86 组互读](../vvc-interop.csv)覆盖 480 帧和 880 次跳转。[变速重排](../vvc-reorder.csv)和[无损请求](../vvc-lossless.csv)差异单列。[32 线程测试](../vvc-latency.csv)逐帧核对延迟输出和结束状态。

[P11.5 AVC](../avc.zh-CN.md)支持静图、动画和混合轨切换。[53 组编码](../avc-encoding.csv)的 VCL 切片一致，[124 组互读](../avc-interop.csv)的有效像素和时长一致。[重排专项](../avc-reorder.csv)单列原版变时长写入和 OpenH264 像素偏差。

[P11.4 JPEG 2000 与 HTJ2K](../jpeg2000.zh-CN.md)支持静图、动画和混合轨切换。[144 组编码](../j2k-encoding.csv)压缩数据与原版逐字节一致。默认解码使用 OpenJPEG。[互读表](../j2k-interop.csv)单列 FFmpeg 的可逆 HTJ2K 重建差异以及原版需拆帧验证的情况。

[P11.3 非压缩静图与动画](../uncompressed.zh-CN.md)支持 `unci`、`uncv` 和原生多分量读写。[互读结果](../uncompressed-interop.csv)覆盖五种交错、Bayer 滤色阵列、分块压缩、变尺寸、循环与跳转。[P11.9](../uncompressed-suites.csv) 补齐 34 个目标的 147 个上游根用例及 62 条分支。原版无损读回 [26 组 Rust 编码](../uncompressed-inputs.csv)，其中 4 组高位深大端 RGB 在原版编码时像素发生变化。

[P11.2 JPEG 静图与动画](../jpeg.zh-CN.md)支持 libjpeg-turbo 编解码和 FFmpeg 解码。与原版核对灰度及彩色平面、帧时长、跨尺寸切换、HEVC 重排切换到 JPEG 和单包无输出上限。

[P11.0–1 解码器选择](../decoder-backends.zh-CN.md)接入 libaom 的 AVIF 解码和 FFmpeg 的 HEIC、AVIF 解码。原版扩展构建已通过此前跳过的 FFmpeg 排空测试。114 组插件对照和 46 组公开动画回放均符合预期。[静图差异](../decoder-differences.csv)涉及 12 条 AVIF 路径。[P11 清单](../p11-plan.zh-CN.md)的 25 个组合均已部分接入，尚未完成全部参数和平台验证。

## 兼容性与性能

[C 和 C++ 客户端对照](../c-catalog.csv)覆盖缩略图、辅助图、深度图、Grid、ICC/NCLX、属性与元数据枚举。[增益图测试](../c-gain-cases.csv)通过项目引用分别解码底图和增益图。

[静图读写 C 接口](../c-api.zh-CN.md)可用原版 libheif 1.23.7 的头文件编译客户端。Linux x86-64 与 ARM64 均已导出 466 / 466 个公开符号，支持从文件、复制或借用内存和 [v1/v2 回调流](../c-stream.csv)读取 HEIC、AVIF，交付 8/10/12 位原生 YUV 和单色平面、RGB8/RGBA8、大小端宽字 RGB(A)。[357 份样本对照](../c-planes.csv)逐通道比较可见像素。另有 [资源限制](../c-limits.csv)、[解码警告](../c-warnings.csv)和 [Grid 回调及取消](../c-progress.csv)对照。[原版 C 和 C++ 客户端](../c-encode.csv)还可创建并填充图像，选择 x265 或 libaom、设置参数并写出 HEIC 和 AVIF 文件或回调流。另见[公开样本重编码对照](../c-encode-public.csv)。[32 组双向互读](../c-author.csv)覆盖缩略图、辅助图、深度图、Exif、XMP、通用元数据和属性关联写入，详见[差异说明](../c-api.zh-CN.md)。[派生图互读](../c-derived.csv)覆盖整张和逐块 Grid、叠加图、身份派生图及增益图封装。[区域操作](../c-areas.csv)覆盖 14 种布局，[显示属性与品牌写入](../c-display.csv)对照 HEIC 和 AVIF 两种格式。[动画对照](../c-sequences-public.csv)逐帧核对 24 帧 HEIC 和 95 帧 AVIF。[插件互读](../c-plugins.csv)覆盖原版 libaom 插件。[P13 发布复核](../p13-final.zh-CN.md)补上了[最后 209 项对照](../p13-final-review.csv)。466 项均在各自行内范围通过验证，仍有[配置、工具与测试差距](../p13-outstanding.csv)，请勿全局替换系统库。

[公开 HEIC 回归](../heic-public.zh-CN.md)收录 6 个来源的 106 份输入。101 份静图的 8 位和宽通道输出共 202 项均与原版逐字节一致，透明图使用原版兼容策略。另有 5 个序列、格式和异常输入对照。与手机实拍分开统计。

[P10 全阶段回归](../p10-regression.zh-CN.md)复跑了 106 条 HEIC 集合路径和 251 条官方 AVIF 路径，未发现新增回归。[50 张结果表](../p10-regression.csv)保留了原版在 B 帧、编辑列表和透明轨上的已知差异。原版 64 个关联用例中 62 个通过、2 个跳过。

原版 libheif 的四项[核心基准](../core-baseline.zh-CN.md)仍可独立运行。当前解码目标为扣除原生解码后 libheif 自身加速至少 2 倍，整进程峰值 RSS 至少降低 30%，保留输入、解码器和完整输出。整体解码速度单列实测收益。固定 dav1d 的 [AVIF 验收](../p204-perf.zh-CN.md)在三台机器共 24 组均达到两项目标。编码只验收互操作性、画质和文件大小。真实图片和个人测量日志请勿提交。

## 历次验收

[P23](../p23.zh-CN.md) 在 Linux x86-64 和 ARM64 各核对 357 份公开文件和 119 帧动画，另验[多描述播放](../p23/p232-switch.csv)、[分离场](../p23/p233-fields.csv)、[四分量 JPEG](../p23/p233-ink.csv)、[插件失败重试](../p23/p234-retries.csv)与[历史 C 和 C++ 客户端](../p23/p235-history.csv)。[P22](../p22.zh-CN.md) 保留上一轮的应用对照。移动真机及屏幕亮度仍待确认。

[P18 验收](../p18.zh-CN.md)补齐上游 210 个分支的验证，新增统一颜色转换、独立透明网格、异步 Alpha 动画和断网重建。自持双平台上，HEIC 搭配 libde265-rs 同时达标 36/36，固定原版 libde265 为 0/36，AVIF 为 1/16。详见[逐项解码对照](../p18/decode.csv)和[96 项剩余功能边界](../p18/gaps.csv)。

[P16 验收](../p16.zh-CN.md)复测了 ImageMagick 与 libvips 各 357 个输入，修复每个应用各 34 项读取差异。546 个活跃用例都有对应的 Rust 测试。两台自持机上，HEIC 搭配 libde265-rs 有 36/36 项同时达到两倍速度与峰值降低 30% 的目标。两端都使用原版 libde265 时为 0/36，AVIF 使用 dav1d 时为 1/16。[分组与逐项结果](../p16/decode-summary.csv)。

[P15 验收](../p15.zh-CN.md)覆盖原版 303 个可直接对照的活跃用例，双方全部通过，其中 25 例使用可选插件。243 个依赖内部 C++ 类的用例已有对应 Rust 测试。两台自持机的 [RGB8 主图解码](../p15/decode-summary.csv)中，HEIC 搭配 libde265-rs v0.1.2 有 36/36 项同时达到两倍速度和峰值内存降低 30%。保留原版 libde265 时为 0/36。AVIF 使用相同 dav1d，速度达标 1/16，峰值达标 16/16。

[P14 收尾验收](../p14.zh-CN.md)已复核 Linux 双架构的 357 份输入、119 帧动画和 58 组编码。原版 303 个直接对照用例中，205 例双方通过、98 例仍有差异。新增[窗口解码](../p141e.zh-CN.md)、[音频预卷](../p141-fragments.zh-CN.md)、[采集坐标转换](../p141-capture.zh-CN.md)和[三平台构建验证](../p143-portable.zh-CN.md)。[两台自持机复测](../p14/decode-summary.csv)中，HEIC 搭配 libde265-rs 有 35/36 项同时达标，AVIF 有 1/16 项同时达标。

[P14.1 有界输入与独立 Alpha](../p141d.zh-CN.md)新增 `FragmentWindow`。取完当前分片的包即可回收输入空间，调用方可保存分片边界并重新定位数据源。106,560 帧的多描述 HEVC 压力测试中，最多保留 39,021 字节输入。此数字只统计压缩输入，完整索引和 C 客户端的进程峰值见[分项实测](../p141d/window.csv)。外部 HEVC 和 AV1 编码器可以分别排空颜色和透明轨。

[P14.1 增量读包与同步分片](../p141c.zh-CN.md)支持按字节追加、截断后补齐，以及在主图、透明和深度轨的共同同步点切片。两份公开动画按时间和按同步点重封装后，各有 119 帧与原版读取源文件的像素、时长一致。`FragmentReader` 保留全部输入，需要调用方设置字节上限。

[P14.1 插件与采集参数](../p141b.zh-CN.md)支持 HEIC、AVIF 序列插件延迟输出和排空。静图重新编码时，显式开启 `libheif-rs:preserve-capture` 可在 HEIC、AVIF 和 `unci` 之间迁移相机参数与传感器表。原版 libheif 在压缩图上可以枚举这些属性，传感器专用接口仍返回空。

[P14.1 分片序列与音轨](../p141.zh-CN.md)支持完整分片文件和 PCM、AAC、Opus 封装。与原版使用同一 C 客户端时，10 万帧 AV1 和 30 万个元数据样本的全量读包峰值分别降低 60.7% 和 76.9%。[这组数据](../p141/long.csv)来自本地 x86-64，仅测容器和读包。

[P14.0 双平台复测](../p140.zh-CN.md)沿用上轮 10 张 HEIC 和 4 张 AVIF。HEIC 搭配 libde265-rs 有 36/36 项同时达标，保留原版 libde265 为 0/36 项。AVIF 的速度达标 1/16，峰值达标 16/16，两项同时达标 1/16。[单核分段记录](../p140/stages.csv)列出 dav1d、像素处理和其他耗时。另见[早期 HEIC 测试](performance.md#早期-heic-测试)。
