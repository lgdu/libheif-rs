# 公开 HEIC 样本回归

从 6 个公开来源固定了 [106 份文件](../benchmarks/heic-public/samples.csv)。其中 101 份是可以读取静态 HEVC 主图的文件，其余 5 份用于检查序列、损坏输入和格式识别。样本按文件内容去重，后缀包括 `.heif`、`.hif` 和实际装有 HEVC 的 `.jpg`。与 iPhone 实拍和官方 AVIF 两组回归分别统计。[动画随机跳转](heic-seek.zh-CN.md)复用其中一份序列，并单独加入 Nokia 的 7 份公开文件。

在 Linux x86-64，Rust 和 libheif 1.23.7 共用 libde265 1.1.3。每种输出分别以 1 和 4 线程预算运行。101 份静图的显示尺寸、底图位深、Alpha 标记、顶层图像数和主图是否为 Grid 均一致。**101 份静图按源位深和转换位深各输出一次，共 202 项与原版逐字节一致。** [逐项结果](heic-public.csv)另外列出 5 份控制输入。

## 来源和使用范围

| 来源 | 文件 | 静图 | 两种输出均一致 | 主要覆盖 |
|---|---:|---:|---:|---|
| [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) | 5 | 5 | 5 | 上游示例集合、clap、奇数尺寸、透明图、编码填充 |
| [heic.fyi](https://heic.fyi/heic-sample-files) | 29 | 24 | 24 | 8 个方向样例、P3、PQ、10 位 4:2:2、12 MP 和 48 MP Grid、错扩展名 |
| [tbraun96/heic-rs](https://github.com/tbraun96/heic-rs/blob/6d22e9208ec35399cf1e886fc9be9fe99ed222d2/tests/fixtures/README.md) | 15 | 15 | 15 | sips、无损 4:4:4、10 位网格、缺少 colr、三图集合 |
| [bigcat88/pillow_heif](https://github.com/bigcat88/pillow_heif/tree/43c45d46a2f8d1fa89a47bedf9a988b3a684cc4e/tests/images) | 27 | 27 | 27 | 8/10/12 位灰度和彩色图、透明度、缩略图属性差异与立体图集合 |
| [gen2brain/h265](https://github.com/gen2brain/h265/tree/a454857e5c410c66a850d16a4381e9058ff18a3b/heic/testdata) | 7 | 7 | 7 | 透明 Grid、色度采样、无损、缩略图 |
| [imazen/heic](https://github.com/imazen/heic/tree/8129717d0510efe0d78019fe08d88bb4fda0c439/testdata/features) | 23 | 23 | 23 | 3 份 iovl、3 份 iden、负偏移、旋转、镜像、10 位 PQ |

heic.fyi 归档中的 `LICENSE.txt` 明确将样本和内嵌 P3 ICC 以 CC0 1.0 发布。heic-rs 在素材目录说明中明确采用 MIT 或 Apache-2.0，作者为 Thomas Braun。其他来源来自公开项目，未将项目代码许可推定为每张素材的独立再分发授权。上游 5 个输入直接读取已校验的 libheif 发布包。其他样本按需从原站拉取，仓库仅保存路径、大小、校验值、测试代码和结果。不要将下载缓存或私人照片提交到仓库。

[取样代码](../benchmarks/heic-public/corpus.py)固定了 Git 提交、CC0 归档地址和归档 SHA-256。采样不包含上游模糊测试目录、其他编码的通用 HEIF、来源不清的照片，以及与 `basic.heic` 内容相同的 `main10.heic`。公开样例不是任何项目完整的测试套件。

## 输出口径和结果

静图包含 72 份 8 位、23 份 10 位和 6 份 12 位。17 份 Grid、14 份带 Alpha、5 份多图集合可能重叠。每份生成两行。按源位深选取其中一行，8 位看 RGB8 或 RGBA8，10/12 位看小端 16 位字内的有效位。Alpha 采用 `AlphaPrecision::Libheif`。比较各通道实际数值、有效位深及显示尺寸。直通、预乘状态延续文件标记。

| 输出方式 | 逐字节一致 | 数值不同 | 仅原版解码 |
|---|---:|---:|---:|
| 8 位底图保持 8 位 | 72 | 0 | 0 |
| 10/12 位底图保持源位深 | 29 | 0 | 0 |
| 8 位底图扩为 10 位 | 72 | 0 | 0 |
| 10/12 位底图降为 8 位 | 29 | 0 | 0 |

### 修复的 13 份文件

对照[修复前的记录](https://github.com/lgdu/libheif-rs/blob/6019a102e39bfe8591b1abd6a06c7ee9f68f0e92/docs/heic-public.csv)，这 13 份图的 26 项输出从 6 项一致提高到 26 项一致。7 份图影响了两种输出，另外 6 份各影响一种。其余 187 行记录未变。

- **5 份小图的编码填充。** `conformance_window_padding.heic`、`checker-64.heic`、`flat-64.heic`、`flat-white-16.heic` 和 `stereo_pair.heic` 编码尺寸为 160×64，SPS 裁后宽度只有 2、16 或 64。[解码前检查](../crates/heif-heic/src/hevc.rs)按[原版面积规则](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/security_limits.cc)将编码像素预算设为 `(ispe 宽 + 64) × (ispe 高 + 64)`，预算下限为 65,536 像素，仍受全局 142,606,336 像素上限约束。实际编码面积乘法溢出、裁剪越界或裁后尺寸与 ispe 不符都拒绝。
- **2 份简写的通道信息。** `rainbow-451x461.heic` 和 `with-alpha-512x512.heic` 主图的 pixi 只写了一个 8 位通道。仅当 hvcC 指定 8 位 4:2:0 时允许这种彩色图写法。SPS 和解码实帧仍要确认位深和采样格式。[回归用例](../crates/heif-heic/tests/decode.rs)同时覆盖错误位深、通道数和 SPS 冲突。
- **5 份高位深透明图。** Pillow-Heif 的 4 份 10/12 位 RGBA 和 imazen 的 `alpha.heic` 可直接[按行转换为 RGBA8](../crates/heif-pixels/src/color/rgba.rs)。原版兼容策略取 Alpha 高 8 位，默认策略仍从原始满量程舍入。另用 48 份合成 HEIC 核对 10/12 位底图、四种采样、三种 Alpha 位深及单图和裁边 Grid，原版兼容策略的 RGBA8 均一致。这组不计入公开文件数。
- **1 份 RGB10 舍入。** `examples/example.heic` 以未指定矩阵的 8 位 4:2:0 为输入。[先升位再转色](../crates/heif-pixels/src/color/wide.rs)时采用原版中间图的 BT.601 系数，保留源 NCLX 和直接转换的行为。原先 17 个绿色分量各差 1，现有 3,279,360 个分量全部一致。

### 控制输入与范围

其他 5 个控制输入各生成一行。序列这一行核对默认静态主图，RGB8 一致。同一文件的动画轨另有 [24 帧三方对照](heic-sequence.zh-CN.md)，不重复计入 106 份文件或 207 项检查。截断文件、品牌损坏文件和伪装成 HEIC 的 JPEG 双方均拒绝解码，但可能在不同阶段停止。AVIF 控制图由原版通用入口使用 dav1d 解码，Rust HEIC 专用入口按预期拒绝。HEVC 改名为 JPG 的反向对照按静图统计，双方可读。

主图回归未覆盖其他图像项的全部像素、深度或缩略图提取、Exif 方向自动应用、ICC 渲染、HDR 显示重建、性能或峰值内存。方向组的图像解码按容器属性处理。

## 复跑

在 Linux 小端机器安装 [原版构建依赖](guide/performance.md#benchmark-upstream-libheif-on-linux)及 Rust 1.85 或更新版本。首次运行从仓库根目录执行，建议预留 1 GiB 临时空间用于最大一张图的逐次比对。

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/heic-public/build.sh
python3 -m unittest discover -s benchmarks/heic-public -v
python3 benchmarks/heic-public/replay.py --download --check
```

样本缓存位于 `target/heic-public/data`。后续去掉 `--download` 即可离线重跑。可用 `--source imazen` 等选择单个来源，或用 `--data` 指向已有的同结构缓存。libheif 组直接使用构建目录，无须额外下载。推送与 PR 的 CI 运行 5 份上游样本和整张结果表的完整性检查。手动运行 CI 时另拉取全部来源。

`--check` 要求结果和已记录的基线相同，完整性测试还要求全部静图像素一致并逐类检查控制输入。修改实现后可先不带此选项运行，检查 `target/heic-public/results.csv` 与文档中 CSV 的差异，再更新记录。缺文件、校验失败、工作进程异常退出、超时、布局异常和线程间像素变化都会中断测试。

CSV 的 `info` 比较元数据，`result` 比较像素输出。两端都能解码时，`changed` 是不同的通道样本数，`max_error` 是最大绝对码值差。每一端成功输出时分别检查 1、4 线程的内容相同，`threads_1_4_equal` 记录 Rust 有输出时的结果。拒读时不填像素误差。
