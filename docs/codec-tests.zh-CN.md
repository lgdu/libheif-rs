# P11.10　编解码器上游用例复核

以 libheif [v1.23.7](https://github.com/strukturag/libheif/tree/v1.23.7/tests) 为准。[8 个目标](codec-upstream.csv)共 60 个根用例、17 条参数或分支。原版执行 73 条 Catch2 记录，702 次断言通过，无跳过。Catch2 会展开 SECTION，循环中的多次检查也可能共用一条记录。矩阵按源码位置计数。

本轮补齐 48 个根用例和 10 条分支。45 个根用例归 P11，AV1 与 HEVC 的 3 个流内尺寸用例归 P6。按阶段分别筛选[测试目标](compatibility/test-targets.csv)、[根用例](compatibility/test-cases.csv)和[分支](compatibility/test-details.csv)，P11 已移植并验证 44/44、211/211、81/81。阶段按每行归属统计，跨阶段的目标与根用例不能相加。后端的功能、配置、跨平台支持另行验收。

## 对照方法

先运行两套原版插件构建中的测试程序。再用 GNU ld 包装测试程序的内存读取调用，保留进入 libheif 的 14 次输入，供 Rust 逐条回放。这个过程保留原版库和测试源码。另取原版编码器写出的 12 个文件，使用 Rust 构造同一输入独立编码。对每一对文件，由两端分别解码，核对尺寸、采样、位深、每个分量的有效字节和压缩数据。重放文件只在本地生成。

| 测试目标 | 根用例 / 分支 | Rust 侧的检查 |
|---|---:|---|
| `ffmpeg_decode_bitdepth` | 2 / 2 | [64×48 单色与 4:4:4](../crates/heif-j2k/tests/upstream.rs) 各验 8、10、12、16 位。显式选择 FFmpeg，按 SIZ 精度解释存储字，逐样本检查 |
| `inband_coded_size_limit` | 5 / 0 | AV1、HEVC、AVC、JPEG 静图在提交解码前检查流内尺寸。另验合法的 AV1 末尾无长度 OBU |
| `jpeg2000` | 40 / 4 | [属性与主头](../crates/heif-core/tests/jpeg2000_upstream.rs) 覆盖通道、层次、调色板、采样、图块、编码参数、转储及不完整头。独立读取主头不放宽完整图像的解码条件 |
| `jpeg2000_openjpeg_grid_limit` | 3 / 4 | 核对 SIZ 参考网格、标记顺序、每块最小长度、块数及 OpenJPEG 图块头预算。区分输入不完整和超限 |
| `jpeg2000_signed_components` | 1 / 2 | OpenJPEG 和 FFmpeg 逐样本检查 10 位无符号对照图。带符号分量返回不支持 |
| `encode_jpeg2000`、`encode_htj2k` | 各 2 / 0 | 1024×768 RGB8 六色图，分别用 OpenJPEG、OpenJPH 有损和无损编码。两端均先转为全范围 BT.601 YCbCr 4:4:4，无损针对转换后的分量 |
| `avc_box` | 5 / 5 | [avcC](../crates/heif-core/tests/avc.rs) 的配置、参数集、完整文本转储与回写字节 |

[逐文件互读](codec-cross-read.csv)的 12 对文件共核对 96,994 字节码流与 9,523,200 字节有效平面，按每对计一次。码流与重建分量全部相同。每份 Rust 文件比原版大 16 字节。`colr` 多 19 字节，`ipma` 的关联多 1 字节，`ftyp` 少 4 字节。此结论限本次输入和后端版本，不能外推到不同插件的重建结果。

## 使用范围

- [原生静图接口](../crates/heif-j2k/src/native.rs)通过 `encode_native` 和 `decode_native_with_backend` 读写分量平面。16 位用 OpenJPEG 编码，解码对照覆盖 OpenJPEG 和 FFmpeg。通用 `PlanarImage` 与动画仍限 8/10/12 位。索引色渲染、带符号像素交付和混合精度仍未支持。
- `DecodeLimits` 中的 `max_tiles` 与 `max_tile_header_bytes` 为额外限制，零表示采用内建上限。头部预算估算 OpenJPEG 的图块元数据，不代表进程峰值。缺少结束标志时，Rust 可在提交原生库之前拒绝解码。
- [静图尺寸预算](../crates/heif-core/src/backend.rs)以声明宽高各加余量后相乘，至少允许 65,536 像素，最终受调用方的硬上限约束。AV1 余量为 128，其余三种格式为 64。[AV1](../crates/heif-core/src/av1.rs) 分开检查配置和图像项，只给末尾无长度的图像项 OBU 补写长度。dav1d、libaom 与 FFmpeg 均解出相同的 64×64 平面。非默认操作点可选较小的空间层，序列头保留全局硬上限，dav1d 核实操作点并按 `ispe` 限制每个实际输出面。以 [Xiph 分层图](avif-alpha.zh-CN.md) 验证第 2 个操作点可解出 360×182。[分层测试](../crates/heif-avif/tests/av1_items.rs) 先核对所选操作点要求的最高空间层是否存在。Apple 截断样本缺少默认点的上层，仍报告布局不支持。显式选点 1 可读底层，选完整的项 2 可读全尺寸图。四种超限输入按错误类别核对，不要求后端报错文本相同。
- 既有 [HTJ2K 多帧和 FFmpeg 差异](jpeg2000.zh-CN.md)及 [AVC 重排差异](avc.zh-CN.md)仍单列。上游用例通过仅覆盖这些源码断言。

## 复现

Linux 下按 [JPEG 2000](jpeg2000.zh-CN.md) 和 [AVC](avc.zh-CN.md) 的构建说明准备原生库。两个构建与重放脚本应使用相同的 `J2K_WORK`、`AVC_WORK` 和动态库搜索路径。已有这两套构建时可直接执行第三步。

```sh
bash benchmarks/sequence/build-j2k.sh
bash benchmarks/sequence/build-avc.sh
bash benchmarks/sequence/test-codec-compat.sh
python3 benchmarks/sequence/j2k.py --check
python3 benchmarks/sequence/avc.py --check
```

[重放脚本](../benchmarks/sequence/test-codec-compat.sh)包含依赖原版输入、平时标为 ignored 的 Rust 测试。[比较脚本](../benchmarks/sequence/codec_tests.py)默认将结果写入 `target/codec-tests`，传入 `--check` 会与仓库两张结果表逐字节比较。`CODEC_TEST_WORK` 可指定重放目录。更换依赖版本时先核对实际码流和像素，再评估摘要变化。
