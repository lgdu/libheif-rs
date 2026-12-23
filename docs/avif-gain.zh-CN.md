# AVIF 的 ISO 21496-1 增益图与 HDR 合成

已接入 AVIF 的 ISO 增益图编码、读取和 HDR 合成。[官方样本逐项结果](avif-official.csv)和[第三方自动识别结果](avif-libavif.csv)分别记录显式选择和自动选择的差异。

## 支持范围

- `heif_avif` 启用 `encode` 后，用 `encode_iso_gain_map` 写入已有的 Y8 或 RGB8 增益图。SDR 底图支持独立 av01 或单层 Grid。网格块的边长为偶数、至少 64 像素并且整除底图边长。10 位 BT.2020 PQ、HLG 反向映射使用单图。底图和增益图可分别设置质量或选择无损编码。PQ 与 HLG 的无损编码保留量化后的 10 位 4:2:0 样本，不能无损还原输入的 RGB16。`derive_iso_gain_map` 可从已经对齐的 SDR 和线性 HDR 图估算正向增益。
- `ImageIndex::iso_gain_map` 按 `tmap` 的两个有序 `dimg` 引用定位图像。`decode_iso_gain_map`、`decode_iso_gain_map_rgb` 和 `decode_iso_gain_map_rgb10_with_threads` 分别读取 Y8、RGB8 和独立的 RGB10 纹理。RGB10 以小端 16 位字保存，不先降为 8 位。增益图与底图各自应用方向变换。
- `decode_iso_hdr_with_options` 支持选择显示亮度余量、输出原色及线程预算，输出线性 RGB16。已覆盖 8 位和 10 位 SDR、PQ 和 HLG 反向映射、限定的 ICC v2 sRGB 配置及非底图色域。Y8 支持等大、半宽半高和四分之一宽高。RGB8 增益图可在底图的 1/4 至 2 倍边长间同比缩放，RGB10 限等大的独立图像。
- 当前仍缺透明 HDR 合成、通用自动择图、嵌套派生图、RGB10 增益图写入和缩放、扩展版本的完整处理，以及原生手机拍摄 AVIF 验收。参见[兼容性矩阵](compatibility.zh-CN.md)和[后续计划](roadmap.zh-CN.md)。

## AOMedia 官方仓库的全量样本

[固定清单](../benchmarks/avif-gain/official.json)按路径列出两个版本的所有 `.avif` 文件和 SHA-256。x86-64 单线程逐个读取主图，在原始有效位深比较宽高、RGB 或 RGBA 布局和全部像素。对含 `tmap` 标记的文件另做两次独立检查，实际图像关联由解析器确认。详见[逐文件结果和拒绝原因](avif-official.csv)。

| 官方来源 | 路径 | 主图一致 | 仅原版可读 | 双方拒绝 | 含 tmap |
| --- | ---: | ---: | ---: | ---: | ---: |
| [av1-avif](https://github.com/AOMediaCodec/av1-avif/tree/bf4c18d1f3971069b75e87d6ee469790589f4f09) | 172 | 127 | 43 | 2 | 0 |
| [libavif](https://github.com/AOMediaCodec/libavif/tree/5fe987bb5a79625e084b92675b7f4193a3ad815e) | 79 | 49 | 28 | 2 | 15 |
| 合计 | 251 | 176 | 71 | 4 | 15 |

251 条路径对应 242 份不同内容，含重复文件、动画、多层图和刻意构造的错误。共同解码成功的 176 份没有像素差异。71 份仅原版可读，按 Rust 首个报错归类，主要是 16 份变换、12 份 AV1 图像布局、12 份 AV1 配置、10 份必要属性和 10 份品牌。另有 11 份其他限制。双方拒绝只表示两套测试入口均未输出图像。这些数字不能直接换算成规范符合率。

### 15 份候选的显式渲染与自动识别

[原版 libheif 对照](../benchmarks/avif-gain/decode.cc)使用通用项目接口显式查找 `tmap`。libheif 1.23.7 未提供同级的完整 HDR 合成接口，对照程序另用独立 C++ 实现合成。以下结果同时给出 [libavif 1.4.2-dev 原生回读](avif-libavif.csv)，便于区分显式读取和自动选择。

| 官方用例 | 数量 | Rust 与 libheif 加 C++ 参考 | 官方 libavif 自动处理 |
| --- | ---: | --- | --- |
| Seine SDR、SDR 大增益图、HDR、HDR 半尺寸增益图 | 4 | 增益图和 HDR 均逐字节一致 | 合成成功 |
| Seine SDR 带 ICC | 1 | 增益图和 HDR 均逐字节一致 | 读取增益图，原生合成接口不支持该 ICC |
| wrongaltr、notmapbrand | 2 | 显式合成一致 | 只选底图 |
| 三份 color 系列，含透明辅助图及不同网格 | 3 | Rust 读出独立增益图，参考入口限定无透明度，双方未完成 HDR | 合成成功 |
| unsupported_gainmap_writer_version_with_extra_bytes | 1 | 均未合成，Rust 拒绝扩展数据 | 合成成功 |
| unsupported_gainmap_version、unsupported_gainmap_minimum_version | 2 | 均未合成 | 只选底图 |
| gammazero、supported_gainmap_writer_version_with_extra_bytes | 2 | 均未合成 | 拒绝 tmap |

两套显式入口有 7 份合成结果一致，另外 8 份均未输出 HDR。官方 libavif 能合成的 8 份中，有 4 份 Rust 尚未通过。上述 5 份正常的 Seine 向量也进入下方的公开计时组，统计时单列重叠。

## 编码互操作、画质与大小

- 每个平台用原版和 Rust 各写出 12 个 Grid 文件，共 24 个（3 种输入、2 种线程预算、Q80 和 Q90、2 个写入端）。每个文件再交给两端分别解码。检查项目类型、尺寸、可见性、`pixi`、`av1C`、引用顺序，以及元数据、底图、增益图与 HDR 输出。两端读取同一文件时结果一致。独立 NumPy 重建与实际 HDR 输出的最大绝对误差为 1 个 RGB16 码值。
- 每个平台另用 Rust 写出 3 个独立底图文件，含 SDR、10 位 PQ 和 10 位 HLG，两套入口均能读取并合成。在 x86-64 另用[官方 libavif API](../benchmarks/avif-gain/check-libavif.py)回读 Rust 的 8 个合成样本（Grid、独立 SDR、PQ、HLG 各配 Y8 和 RGB8），全部识别并成功生成线性 BT.2020 RGB16。这项第三方检查验证参数、布局和渲染成功，未对 libavif 输出作逐像素判等。
- Rust 隐藏增益图，将可见的 `tmap` 放在 `altr` 组第一位并保留底图作为主图。原版通用接口构造的两份对照只被 libavif 自动识别为底图。该参考写法隐藏了 `tmap` 且缺少优先分组。参见[官方读图条件](https://github.com/AOMediaCodec/libavif/blob/5fe987bb5a79625e084b92675b7f4193a3ad815e/src/read.c#L5920-L5922)。尚未验证手机相册的自动 HDR 行为。

两平台的 Q80 和 Q90 交叉测试均核对底图、增益图和显示结果的 MAE 与 PSNR，并比较实际文件字节数。

## 解码计时方法

[复测命令](../benchmarks/avif-gain/README.md)使用 Linux 原生进程。基准 A 为 libheif 1.23.7、dav1d 1.5.1 和独立 C++ 合成，D 为 Rust 容器与合成加相同版本的 dav1d。两侧编码使用 libaom 3.12.1。原版仅启用 AV1，解码进程仍加载编码库 libaom。Rust 解码进程仅链接 dav1d 作为编解码后端。小图的进程峰值会受驻留库影响。

- 时间从内存中的压缩数据开始，至 1 档显示余量的线性 BT.2020 RGB16 完成，包含容器、两幅图的解码、转换和合成，排除文件读取、编码、输出写盘和校验。两端各预热 2 次，12 轮按 AD、DA 交替启动新进程，取各自耗时中位数。
- 峰值 RSS 取每端 12 次 Linux `wait4` 的最大值，包含输入、动态库、解码器、工作缓冲和完整输出。加速比为 A 耗时除以 D 耗时，内存降幅为 1 减 D 峰值除以 A 峰值。逐项按未舍入的结果判断，目标分别为至少 2 倍和至少 30%。
- x86-64 绑定 CPU 4 或 0、1、3、4，ARM64 绑定 CPU 1 或 0、1。并行指相同的 CPU 预算。原版每个 dav1d 解码器用 1 线程，Grid 和参考合成可并行。Rust 的网格预算用于独立图块，每块一个解码线程。独立 RGB10 增益图可在帧内并行。直接编码的单张底图只有一个图块，线程预算不保证各阶段满载。

### Grid 对照

两端解码同一份 Rust 写出的 Q90 文件，底图为 2×2 Grid，增益图半宽半高。S 是 512×384 合成纹理，P 来自 iPhone 15 Pro 的 P17 中心裁切，1536×1152，Display P3 转 sRGB 并裁剪，增益图 Y8。T 来自 OpenHarmony 对照 T01 的 1920×1056 中心裁切。S 和 T 的增益图为 RGB8。三者统一使用 0 至 2 档曲线和 1/64 偏移。P 和 T 属于 HEIC 素材重编码，单列在此。

首轮两平台各测 3 份文件、2 种 CPU 预算，峰值内存通过 12/12 项，耗时通过 0/12 项。

### 未重编码的公开 AVIF

[公开文件清单和校验值](../benchmarks/avif-gain/public.json)共 18 份，全部保留原文件。L1 至 L5 为 libavif 的 Seine 系列，依次为 SDR、两倍边长纹理、带 ICC、PQ 等大纹理、PQ 半尺寸纹理。C 来自 Chromium。K 是金泽城，Y 来自 blog.yuo.be，E01 至 E10 来自 Eric Chan 的十张照片。K、Y 和 E 系列均为 10 位底图配等大三通道 10 位增益图。

单核校验覆盖全部 18 份。固定计时集覆盖五份 Seine、C、K、Y 和 E 系列里文件最大与最小的 E06、E08。可用 `--all-times` 追加其他 8 张照片的并行比对和计时。
