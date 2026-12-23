# 像素操作、静态多图与透明度

> 历史结果沿用包含库内输出的总堆峰值。现行[验收口径](working-memory.zh-CN.md)在两端排除最终有效输出。本文数据未按新口径复测。

本轮使用 libheif 1.23.7 和本地合成图对照。两种格式都能读取和切换多图主图、写入双图集合与缩略图、编解码带独立 Alpha 的 RGBA8。这里的文件和像素结果用于验证功能。带 Alpha、多图、缩放和重采样尚无单独性能结论。[12 位编码和宽通道性能](p6-encode12-wide.zh-CN.md)仅包含不透明图片。

## P6 第十、十一批

| 接口 | 已核对的行为 | 边界 |
| --- | --- | --- |
| [Image 和 PlanarImage 的 scale](../crates/heif-pixels/tests/scale.rs) | 8 组尺寸变换 × RGB8 及 12 种原生布局。104/104 的可见样本、尺寸、位深与原版一致 | 最近邻坐标向下取整，色度坐标也按全图比例。Rust 保留源色彩描述，原版缩放结果可能丢弃 NCLX |
| [PlanarImage::resample_chroma](../crates/heif-pixels/tests/sampling.rs) | 4:2:0、4:2:2 到 4:4:4 可选近邻或双线性，反向可用平均。8/10/12 位均保留 Y | 只接受同位深，拒绝恒等矩阵 GBR。显式转换不改变 RGB 解码默认近邻策略。未接入 SharpYUV |
| [PlanarImage::from_planes 和 PlaneView::copy_to_planes](../crates/heif-pixels/tests/region.rs) | 每平面独立的正字节步长，末行可无尾部填充。输出先校验所有目标范围，保留行间填充 | 外部 10/12 位是小端 16 位字。直接借用原生行时仍用本机字节序 |
| [crop、extract_area、extend_with_zero](../crates/heif-pixels/src/region.rs) | 按四边裁剪、按原点和宽高提取、向右和向下补零 | 裁剪起点不对齐时先双线性升采样，提取区域时色度起点向上取整。只接受图内起点 |
| [容器 pasp](../crates/heif-core/tests/items.rs) | PrimaryItem 保留原始水平和垂直间距，pixel_aspect_ratio_or_default 缺省为 1/1。SingleImage::with_pixel_aspect_ratio 可写非等值间距 | 不约分，相等时省略属性，不改编码器的序列参数 |
| 编解码线程 | 两端的原生平面、借用与复用、宽通道、无损编码，以及 HEIC 原地输入都有对应的 `_with_threads` 接口 | 预算 1–64，默认 1。具体调度由后端决定。按 ID 解码与带缩略图的编码为单线程预算。HEIC Alpha 的默认线程见下文 |

重采样的 [C 对照](../crates/heif-pixels/tests/sampling.c)覆盖 96 组双线性和平均转换。84 组完整比对一致。另 12 组奇宽 4:4:4 到 4:2:2 中，原版没有写入两个色度平面各自最后一个样本。对照排除这 24 个值，其他可见样本一致。Rust 对末样本复制有效边缘，测试另与源样本核对。近邻和双线性还对照独立计算的 486 种小尺寸及位深组合。

本轮移植上游 4 条双线性、1 条最近邻缩放和 2 条区域提取用例。另有 2 条异常平面用例核对了 Rust 错误，缺少 C 错误码与子码，计为部分移植。[测试清单](compatibility/test-cases.csv)记录原始位置与断言范围。

[AVIF 探针](../tools/compatibility/probe.py)核对三个位深、四种采样的 RGB8，并分别修改单色、4:2:2、4:4:4 的 av1C 色度位置为 0–3。36 个变体的像素都与原版一致。上述布局没有对应的码流字段。4:2:0 仍校验实际色度位置，拒绝保留值 3。

## P7 静态图集合

[ImageIndex](../crates/heif-core/src/item/index.rs)借用文件，按 ID 枚举 item、顶层图和引用，按需解析所选图的数据。支持 infe v2/v3、16/32 位 ID。重复 ID 和悬空引用返回错误。图像类型被索引并不代表已有相应解码器。

- `decode_item` 和 `decode_item_planar` 按 ID 读取独立不透明图片或缩略图，未知 ID 返回错误。主图由 pitm 决定。
- `file_with_primary` 返回新的文件副本，只替换原有宽度的 pitm ID。目标须是可见、无保护、无出向引用且不带辅助图的独立 HEVC 或 AV1 图像。文件上限 256 MiB。
- [mux_collection](../crates/heif-core/src/pair.rs)把两份本库标准单图文件封装成 ID 1 和 2，主图可选。[mux_thumbnail](../crates/heif-core/src/pair.rs)把第二张更小的图片绑定给第一张。两端须为同一编码、同一 RGB8 布局（有损 4:2:0 或无损 GBR），不重新压缩。输出上限 256 MiB。尚无任意数量图片的通用编辑器。
- [encode_with_thumbnail](../crates/native/thumbnail.rs)直接从原始 RGB8 生成缩略图，最长边受限，按比例缩放后宽高向下取偶。原图已在边界内时省略缩略图，舍入到零时返回错误。

[原版生成器](../tools/compatibility/multi_image.c)在两张顶层图之间插入缩略图，令 ID 3 为主图。Rust 核对 ID 1、2、3 的 RGB8 与 I420，再将主图改为 1，原版重读确认关系和像素不变。[反向对照](../tools/compatibility/multi_image.rs)用 192×144 和 129×97 两张独立图构建双图文件，另用边长上限 97 生成 96×72 缩略图。Q80 下 HEIC 双图和缩略图文件分别为 8,036、8,516 字节，AVIF 为 3,629、3,851 字节，四份均与原版逐字节一致。无损双图与缩略图另有 Rust 内部回读测试。

## P7 RGBA8

[decode_rgba](../crates/native/rgba.rs)在没有辅助图时补 255。有透明通道时仅接受一张同编码、同尺寸的 8 位 Alpha 辅助图。读取 auxl、auxC 和 prem，保留是否预乘的标志。普通 RGB8、原生平面及宽通道接口不承诺处理独立 Alpha。

[encode_rgba](../crates/native/encode_rgba.rs)把 RGB 和单色 Alpha 分开编码，再写入同一文件。调用方负责提供与预乘标志一致的像素。两个平面沿用同一质量模式，Q80 下透明度也有损。AVIF 有损 Alpha 使用 PSNR 调优。

**HEIC 透明度的线程行为。** [原版](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/context.cc#L1770-L1782)为 Alpha 另建编码器，只拷贝可枚举的参数，主图的私有 `x265:pools` 和 `x265:frame-threads` 不会继承。Rust 默认保留相同行为。需要限制两个阶段的线程时，使用 `encode_rgba_with_threads` 指定 1–64。两个阶段依次执行。AVIF 的 Alpha 继承 libaom 线程预算。

起初 Rust 给 HEIC Alpha 也强制指定了单线程。Ubuntu 上原版的 Q80 透明图为 3,393 B，Rust 为 3,387 B。保持输入不变，仅切换 x265 的工作线程池即可在本地复现这 6 B 的差异，回读像素相同。波前并行处理会影响码流，下面的字节数是本地结果。测试在同一环境内逐字节比较双方文件，未固定跨机器的大小，也不用于推导透明图性能。

[透明图回归测试](../tools/compatibility/multi_image.rs)覆盖 1×1、5×3、31×64、64×64、65×67、127×65、128×96、129×97、254×159、321×241。两种格式各测普通和预乘 Alpha、Q80 和无损。两套实现分别重读双方的文件，80 组完整文件、颜色、Alpha 和预乘标记均一致。40 组无损逐字节还原原始 RGBA。本机 40 组 Q80 的 Alpha 相对原始样本最大绝对误差为 1。

前三种尺寸的源图全部透明，较宽的图还覆盖半透明和不透明区域。下表列出其中 129×97 的文件大小。

| 模式 | AVIF 大小（字节） | HEIC 大小（字节） |
| --- | ---: | ---: |
| 普通透明 Q80 | 1,661 | 3,387 |
| 预乘透明 Q80 | 1,480 | 2,962 |
| 普通透明无损 | 1,421 | 15,737 |
| 预乘透明无损 | 3,927 | 13,819 |

## HEIC 4:4:4 低质量诊断

[质量扫描](../benchmarks/libheif/check_heic444.py)覆盖两种尺寸（5×3 和 129×97）、梯度和噪声、三种位深及 Q0–100。1,212 份文件均与原版逐字节一致，双方用 libde265 1.0.15 解出的原生样本均一致。用 FFmpeg 7.1.5 独立解码相同 HEVC 码流有 226 项差异。

| 位深 | FFmpeg 有差异 | 涉及亮度 | 本组合中有差异的最高质量 |
| --- | ---: | ---: | --- |
| 8 位 | 70 / 404 | 0 | 129×97 噪声 Q18，其他 Q16 |
| 10 位 | 70 / 404 | 0 | 129×97 噪声 Q18，其他 Q16 |
| 12 位 | 86 / 404 | 38 | 129×97 噪声 Q22，其他 Q20 |

另取包含全部差异的 327 组码流做后端诊断。直接调用 x265 4.1 的 NAL 均与原版提取结果相同。libde265 1.0.11、1.0.15 和 1.1.3 的结果彼此一致，有 210 组与 x265 的重建样本不符，均出现了大于 51 的色度量化参数。仅在独立诊断构建中把该值限制到 51，327 组均与 x265 重建一致。12 位还涉及 FFmpeg 7.1.5 在高量化参数下的[反量化处理](https://github.com/FFmpeg/FFmpeg/commit/c11f95d1878dc35c5618326c83c0c70090eb9713)。这些现象依赖后端版本和图像内容，不能据此规定一个通用质量下限。正式基准继续用未经修改的后端，保留跨解码器不一致即停止的检查。

## 12 位 HEIC 复用输出复测

[第七批](p6-12bit.zh-CN.md)的 4K 4:2:2 渐变图在 31 轮单独复测中为 1.89×。这次使用相同输入文件（SHA-256 一致），对照普通行复制 [f55c982](https://github.com/lgdu/libheif-rs/commit/f55c982) 与[大缓冲区流式写入](https://github.com/lgdu/libheif-rs/commit/2fbdb90)。在 x86-64 AVX2 上，复用的紧排输出至少 16 MiB 且宽度至少 2048 时，对每行中完整对齐的缓存行用非临时存储指令，首尾正常复制。返回前执行存储屏障。其他输出保持原路径。优化不改变数据格式、后端或计量边界。

沿用[验收协议](benchmarks.zh-CN.md)，单线程，2 次预热，耗时和堆峰值各 31 轮，原版和 Rust 都核对 RGB8、I212 和 NCLX。共享机器上 CPU 4 先常规后流式，CPU 1 反向。不同核的任务可并行。表内为核心耗时，P95 和 P99 按排序后的第 30、31 项取值。每组单独与当次原版对照。

| CPU | Rust 复制方式 | P50 原版 → Rust（ms） | 提速 | P95 原版 → Rust（ms） | P99 原版 → Rust（ms） |
| --- | --- | ---: | ---: | ---: | ---: |
| 4 | 普通 | 13.501 → 6.869 | 1.97× | 16.910 → 16.918 | 34.656 → 32.780 |
| 4 | 流式 | 15.401 → 2.363 | 6.52× | 24.891 → 9.949 | 26.180 → 32.012 |
| 1 | 流式 | 13.237 → 2.252 | 5.88× | 16.446 → 4.847 | 17.384 → 16.137 |
| 1 | 普通 | 15.388 → 6.794 | 2.27× | 34.458 → 13.220 | 147.078 → 17.697 |

四组原版核心堆峰值均为 34,026,039 B，Rust 均为 0 B。零值仅指库在复用路径没有新增堆分配。调用方提供 33,177,600 B，原生帧也占用内存。两组流式写入均满足核心目标。若每次都让调用方先分配并触碰所有页面，按逐轮合计取中位数，CPU 4 和 1 分别为 12.678 和 11.945 ms。此时不满足 2×。本次未计入立即重读输出的下游成本。共享机器的尾部波动明显，CPU 4 的流式 P99 高于原版。31 轮的 P99 就是最大值，需独占硬件复核。

CPU 4 同时对原先的两张图分别测三种输出。下列结果对应普通行复制版本。流式优化仅触发上表的 4K 复用路径，1080p 单色的输出只有 4,147,200 B。

| 图像 | 输出 | 原版 → Rust 核心 P50（ms） | 提速 | 核心堆降幅 | 同时达标 |
| --- | --- | ---: | ---: | ---: | --- |
| 4K 4:2:2 | 独立 | 13.786 → 12.882 | 1.07× | 2.49% | 否 |
| 4K 4:2:2 | 复用 | 13.501 → 6.869 | 1.97× | 100% | 否 |
| 4K 4:2:2 | 借用 | 13.572 → 0.018 | 774.77× | 100% | 是 |
| 1080p 单色 | 独立 | 2.001 → 1.156 | 1.73× | 2.55% | 否 |
| 1080p 单色 | 复用 | 1.886 → 0.728 | 2.59× | 100% | 是 |
| 1080p 单色 | 借用 | 1.922 → 0.017 | 115.46× | 100% | 是 |

独立平面峰值已经等于返回值所需的完整样本字节数。借用只建立视图，未遍历像素，不可用来替代独立输出指标。1080p 单色复用输出的 P95 为 3.532 → 1.013 ms，P99 为 12.839 → 1.071 ms。此前各批次的通过率保留原始测量结果。

## 复现

先按 [README](../README.md) 构建原版和 release 对照程序。质量扫描遇到任一差异时会保存 CSV 并返回 1。逐图记录只保留在本地。

```sh
cargo test --locked -p heif-pixels --test scale --test sampling --test region -- --include-ignored
cargo test --release --locked -p heif-avif -p heif-heic --features encode --test multi_image -- --include-ignored --nocapture
python3 tools/compatibility/probe.py
# 每个输入单独放一个目录。复测其他输出时改用 --planar 或 --borrowed。
taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --case heic-decode \
  --corpus /path/to/synthetic-heic --planar-into --threads 1 --warmup 2 --runs 31
python3 benchmarks/libheif/check_heic444.py --sweep --output bench-results/heic444-sweep.csv
```
