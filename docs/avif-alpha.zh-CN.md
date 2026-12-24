# AVIF 官方样本回归与透明 HDR

**原版 libheif 能解码的 247 份主图，Rust 全部逐字节匹配。** 相比[上次记录](https://github.com/lgdu/libheif-rs/blob/9e79af6c3512921151d0d321a007180602294416/docs/avif-official.csv)，补齐了 71 份。Rust 还可以直接读取 Quebec 指定的操作点。其余 3 份双方的默认主图入口均未输出图像。新支持的 4 份透明 HDR 样本在 1、4 线程下均通过，结果与线程数无关。

[完整结果](avif-official.csv) · [71 份逐项归因](avif-triage.csv) · [透明度与颜色误差](avif-alpha.csv) · [复测方法](../benchmarks/avif-gain/README.md) · [兼容性矩阵](compatibility.zh-CN.md)

## 回归范围

在 Linux x86-64 上对照 libheif 1.23.7。两端均用 dav1d 1.5.1。[固定清单](../benchmarks/avif-gain/official.json)含 251 条路径、242 个不同的 SHA-256。逐路径验证输入摘要，单线程回读静态主图，比较宽、高、有效位深、通道数和完整 RGB 或 RGBA 缓冲区摘要。另对 15 份含 `tmap` 的候选分别检查增益图和显示结果，共记录 281 次比较。动画文件只读取独立的 `pitm` 主图。

| 入口 | 检查数 | 早期一致 | 本轮一致 | 仅一端成功 | 双方拒绝 |
| --- | ---: | ---: | ---: | ---: | ---: |
| av1-avif 主图 | 172 | 127 | 170 | 1（Rust） | 1 |
| libavif 主图 | 79 | 49 | 77 | 0 | 2 |
| 增益图 | 15 | 7 | 11 | 0 | 4 |
| 显式 HDR RGB16 | 15 | 7 | 11 | 0 | 4 |

15 份候选包含错误文件和非默认显示图。libheif 1.23.7 在这里负责容器、AV1 解码和像素转换，HDR 由[独立 C++ 实现](../benchmarks/heic-iso/reference.cc)合成。本次参考入口增加了直通透明底图、可兼容的新版写入端、未指定原色的 PQ 及横纵不同倍率的支持。参考输出只比较颜色，透明度另行核验。共同拒绝不算通过。上述数字不代表完整 AVIF 规范覆盖率。

## 两种交错输出精度

本轮重跑 251 份主图和 30 项增益图、显示结果。对照[修复前的 281 行记录](https://github.com/lgdu/libheif-rs/blob/8b9833f673ba16f6d4c9262e40fa12f5de498dea/docs/avif-official.csv)，只有 Quebec 的主图一行发生变化。247 份双方可读的主图中有 218 份 RGB 和 29 份 RGBA。29 份带 Alpha 的主图再用 `AlphaPrecision::Libheif` 各读一次。默认和兼容两种输出均与原版逐字节一致，明细见 [alpha_bits、compat_rust 和 compat_result 三列](avif-official.csv)。其余行不涉及策略，这三列留空。

| 底图与 Alpha 位深 | 按原位深解码 | 补测 RGBA10 |
| --- | ---: | --- |
| 8 + 8 | 19/19 | 原版兼容模式 19/19 一致，默认模式 19/19 通过独立舍入验证 |
| 10 + 10 | 9/9 | 已按原位深覆盖 |
| 12 + 12 | 1/1 | 保持 RGBA12 |

[额外的 19 份 RGBA10 对照](avif-alpha-precision.csv)共 9,260,592 像素，默认 RGB 与原版完全一致。8 份共 11,386 个 Alpha 样本因满量程舍入与原版复制高位相差 1，其余相同。两种策略均保留原始 8 位透明度的全部层次。这批官方图没有可读的异位深组合，保留 10 或 12 位 Alpha 的能力由[合成图的全码值测试](alpha-depth.zh-CN.md)验证。

## 四份透明 HDR

用 `heif_avif::decode_iso_hdr_rgba_with_options` 取线性 RGBA16 小端输出。RGB 按返回的 `headroom` 标度解释，直通 Alpha 单独映射至 0–65535。未附透明图时 Alpha 取满值。增益只应用于 RGB，包括完全透明位置的颜色。带 `prem` 的底图现在支持[先反预乘再合成](alpha-depth.zh-CN.md)，本表的 4 份文件均为直通输入。原有 RGB16 接口仍要求无透明度。

四份图均为 10 位 PQ 底图、10 位直通 Alpha 和 RGB8 增益。无 ICC 且 PQ 原色为 2 时按 BT.709 原色解释。测试以 203 cd/m² 为 SDR 白，底图 3 档、备用图 0 档、目标 1 档，增益权重为 −2/3，输出 BT.2020。每份图均比较 1 线程与 4 线程输出，核验全部像素和元数据。

| 文件（省略 .avif） | 主图 | 增益图 | 覆盖点 | 对齐 SDR 白后相对 libavif 的平均绝对误差 | 最大误差 |
| --- | ---: | ---: | --- | ---: | ---: |
| color_grid_alpha_grid_gainmap_nogrid | 512×600 | 64×80 | 主图与 Alpha 各自分块，独立增益图 | 121.55 | 8,119 |
| color_grid_gainmap_different_grid | 512×600 | 128×160 | 主图和增益图网格不同 | 225.34 | 50,783 |
| color_nogrid_alpha_nogrid_gainmap_grid | 128×200 | 128×160 | 独立底图和 Alpha，增益图分块 | 206.96 | 37,423 |
| unsupported_gainmap_writer_version_with_extra_bytes | 100×100 | 50×50 | 写入版本 99、最低读取版本 0，附加 4 字节 | 119.41 | 3,013 |

以上为 x86-64 上默认合成与 libavif 的差异。使用下方可选接口时，直接对照 libavif 输出。

**默认合成的三种检查**

- 同一文件的主图、增益图和 HDR RGB16 都与 libheif 加独立 C++ 参考逐字节一致。四份文件的 Alpha16 都与 libavif 解码的原始 10 位透明度按最近整数展开后的值完全一致。
- [独立 NumPy 重算](../benchmarks/avif-gain/alpha-libavif.py)使用 Rust 解出的 RGB10 和 RGB8，在像素中心双线性缩放，按 PQ、增益参数和原色矩阵计算。两种线程预算下，四份 RGB16 的最大误差均为 0。
- 表中误差以 16 位通道码值计，比较的是官方 libavif 1.4.2-dev 自己的完整合成结果。libavif 先缩放 YUV 平面再转 RGB，线性整数输出在 SDR 白处截幅。本项目先转 RGB 再插值，满量程为两倍 SDR 白。将 Rust 结果倍增并截幅后仍有局部大误差，尤其是分块增益图。用 libavif 自己缩放的输入重算，其相对原生输出的平均绝对误差低于 0.10，最大为 3。两条路径的默认输出不能互作逐像素基准。

## 可选的 libavif 兼容合成

```rust
let image = heif_avif::decode_iso_hdr_rgba_libavif(&data, 1, 1.0)?;
assert_eq!(image.headroom, 1.0);
```

第二个参数为线程预算，第三个参数为显示余量的档数。在上表四个文件中，目标 1 档仍使用 −2/3 的增益权重。输出为线性 BT.2020 RGBA16，小端存储。65535 对应 SDR 白，高于 SDR 白的颜色截幅。需要保留高光时继续使用默认接口。

兼容路径先拼接增益图的三个 YUV 平面，按目标分辨率缩放，再做中心对齐的色度插值和 RGB8 量化。底图先量化为 RGB10，用 203 cd/m² 白点还原 PQ 线性值，应用增益并转换原色。参考使用固定版本的 libavif、随源码提供的缩放器和 `-ffp-contract=off`。x86-64 与 ARM64 原生缩放器采用不同水平插值精度，逐项核对同一平台上的结果。

4 份透明 PQ 文件在两个平台的单核和并行模式下共 16 组。[同平台 libavif 对照](avif-hdr-compat.csv)的 RGB16 最大误差为 0，Alpha16 全部一致。总计 7,800,000 个颜色通道值，差异 0 个。各平台的历史对照见 `compat16` 和 `compat_alpha16` 列，后者使用原始 Alpha10 的整数换算。

当前支持全范围的 10 位 PQ 4:4:4 底图和 8 位 4:2:0 增益图。底图原色限定 BT.709 或未指定，两图矩阵限定 2、5、6。增益图按底图原色应用，单轴最大 16384 像素，从增益图到输出的缩放比为 1/2 至 8。底图或备用图带 ICC、底图含裁切或方向变换、增益图带方向变换时会拒绝。两端余量上限 7 档。该接口为 Rust 实现，无需链接 libavif。

本轮另在 x86-64 直接对照了 libavif 的 RGBA16 第四通道和单精度舍入。此前双平台验证以解出的 Alpha10 做整数换算，见[可选路径的精度差异](alpha-depth.zh-CN.md#可选的-libavif-模式)。

兼容路径以单精度判断显示余量和底图余量是否相同。两者相等或底图和备用图余量相等时，不应用增益与偏移。增益图优先使用容器的 nclx，没有 nclx 时使用全范围 2/2/2。旧式有限范围 10 位 Alpha 先将 64–940 映射到 0–1023，再换算到 16 位。上述边界由[合成文件](../crates/heif-avif/tests/alpha_gain.rs)和[单元测试](../crates/native/hdr/libavif.rs)另行验证。

## 原先仅原版可读的 71 份

按上轮首个错误分组，每份只计一次。[逐文件列表](avif-triage.csv)保留仓库和相对路径，区分同名文件。

| 原先阻塞点 | 数量 | 当前行为与边界 |
| --- | ---: | --- |
| 独立图几何变换 | 16 | 交错 RGB(A) 支持先按整数窗口裁剪，再按关联顺序旋转、镜像。颜色与透明图分别处理。原生平面不隐式重采样 |
| AV1 图像布局 | 12 | 检查单展示帧，允许未置静态标志的完整序列头及受限渐进图，拒绝多个展示帧 |
| AV1 配置 | 12 | 支持 Profile 2 单色和低于 12 位的隐式 4:2:2，实帧必须符合配置 |
| 必要属性 | 10 | 按操作点读取单时间层的最高空间层，拒绝未输出的指定层 |
| avis 品牌 | 10 | 解析独立主图。[动画入口](avif-sequence.zh-CN.md)另行验证 |
| 网格及透明图引用 | 5 | 允许独立 Alpha 网格、与颜色共用同组图块的 Y 平面、每块单独关联或共用透明图。部分覆盖和不一致的图块仍拒绝 |
| 其余单例 | 6 | 12 位 4:2:2 配置冲突、缺 Alpha 尺寸、多目标 auxl、扩展 pixi、Display P3 的 matrix 12、pymd 金字塔主图 |

12 位 4:2:2 的旧文件仅在配置中含完整且与图像开头相同的独立序列头、尺寸和实帧一致时兼容。缺少 Alpha 尺寸只允许单一直接关联的已编码底图提供尺寸，仍核验单色实帧。带 HDR 元数据的 BT.2020 matrix 10 样本采用与上游相同的非恒定亮度近似。金字塔只验证分组与独立主图关系，尚无通用分辨率选择。

## 原先双方拒读的四份主图

**现在默认入口能读 248 份。** Quebec 的 360×182 主图由 Rust 直接解码，libheif 1.23.7 仍然拒绝。另两份可显式指定图像项或操作点，均不计作默认主图成功。混合采样的 Grid 继续拒绝。全程读取固定原件，无须修改文件或关闭尺寸检查。

| 官方样本 | 文件与默认入口 | 显式读取及验证 |
| --- | --- | --- |
| [Xiph · quebec_3layer_op2.avif](https://github.com/AOMediaCodec/av1-avif/blob/bf4c18d1f3971069b75e87d6ee469790589f4f09/testFiles/Xiph/quebec_3layer_op2.avif) | 有效的分层静图。文件声明 `a1op=2`、`lsel=65535`、`ispe=360×182`。原版检查 1436×730 时触发 151,280 像素限制。Rust 按操作点 2 输出 360×182 | 默认入口和显式点 2 的 8 位 YUV 与 libavif 主图一致。请求点 0 会与文件声明冲突 |
| [Apple · truncated_elementary_stream.avif](https://github.com/AOMediaCodec/av1-avif/blob/bf4c18d1f3971069b75e87d6ee469790589f4f09/testFiles/Apple/edge_case_testing/non_compliant/truncated_elementary_stream.avif.txt) | 上游列为不合规。主项 1 只包含完整底层，缺少默认操作点 0 要求的第二层。原版触发尺寸限制。Rust 拒绝将底层冒充完整主图 | 项 1 显式点 1 的 1024×768 与 libavif 一致。另选完整项 2 的 2048×1536 与原版 libheif 一致 |
| [Android · Chimera-AV1-10bit-480x270.avif](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/android_jni/avifandroidjni/src/androidTest/java/org/aomedia/avif/android/AvifDecoderTest.java#L116-L120) | 可播放的 `avis` 序列，缺少指定静态主图的 `pitm`。两端默认主图入口拒绝，libavif 强制选择主图也拒绝 | Rust 按 ID 1 解码独立的 `av01` 项，480×270 的 10 位 YUV 与该文件的轨道首帧一致。另由 [SequenceDecoder](avif-sequence.zh-CN.md) 直接播放 95 帧，与 libavif 的时长和像素全部一致 |
| [libavif · color_grid_alpha_grid_tile_shared_in_dimg.avif](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/tests/gtest/avifdimgtest.cc#L33-L49) | 人工修改的反例。彩色网格的最后一格从 4:4:4 图块 5 改指单色图块 10，与其余三格采样冲突 | Rust、libheif 和 libavif 均拒绝。合法共享的 `color_grid_alpha_grid_shared_tiles.avif` 在两端逐字节一致 |

### 解码边界

- [AVIF 的操作点和空间层规则](https://github.com/AOMediaCodec/av1-avif/blob/bf4c18d1f3971069b75e87d6ee469790589f4f09/index.bs#L252-L262)区分操作点索引和空间层 ID。Quebec 的操作点 0、1、2 分别能到达 1436×730、718×366、360×182。选定非零点前检查序列头和索引，帧面积不得超过声明的 `ispe` 面积。解码后再次检查单时间层、连续空间层、最高层、尺寸、采样及位深。缺层、冲突或额外展示帧都拒绝。
- `heif_avif::decode_item_planar_at_operating_point(data, id, point, threads)` 只处理无变换的不透明独立项。文件已写 `a1op` 时调用方不能覆盖，即使该值为 0。没有 `a1op` 时常规入口选择操作点 0，不自动尝试其他点。
- [序列品牌](https://github.com/AOMediaCodec/av1-avif/blob/bf4c18d1f3971069b75e87d6ee469790589f4f09/index.bs#L713-L732)没有指定主图时，`PrimaryItem::avis_still` 限主品牌为 `avis`、无 `pitm`、无 `iref`、只有一个可见、未保护、无变换且非辅助的独立 AV1 项。调用方可将实际 ID 交给 `decode_item` 或 `decode_item_planar`。不推断主图，不扫描轨道寻找替代帧。Netflix 同名样本另有 `pitm`，一直可直接解码。
- [混合采样负例的构造方法](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/tests/data/README.md#L565-L575)和[上游的网格配置检查](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/src/read.c#L1357-L1387)说明了拒读依据。只有图块配置一致时才接受共享，不能靠忽略错格、猜测引用或补色恢复。

### 独立复核

[四组原生平面记录](avif-selection.csv)按可见行比较 Y、Cb、Cr，均为 4:2:0。10 位样本存为小端 16 位字。Rust 的显式操作点入口分别跑 1 和 4 线程，另测普通按 ID 入口及 Quebec 默认主图入口。原版 libheif 对完整项 2 开启源 NCLX 直通，避免默认输出配置触发色彩转换。其余三组用固定版本的 libavif 1.4.2 交叉验证。三个前端都使用 dav1d 1.5.1，所以这些结果验证的是容器、层选择与像素交付。复跑见[对照程序说明](../benchmarks/avif-gain/README.md#av1-picture-selection)。

## 增益图负例

另有 4 份候选能读主图，但均未输出增益图和 HDR。分别是零 gamma、版本 0 写入端带多余数据、非零最低读取版本、非零项目版本。新版写入端仅在最低读取版本为 0、保留位和已知字段合法、负载不超过 64 KiB 时允许附加数据。

[双平台复测](avif-hdr.zh-CN.md)另外对默认接口的完整 RGBA16 进行逐字节比较并计时。
