# P13.6–P13.12　Linux 候选验收

**结论**　[7d79f85](https://github.com/lgdu/libheif-rs/tree/7d79f85749536697f30890d781b2fe8917849e98) 在 Linux x86-64 和 ARM64 完成了限定范围的原版客户端对照，可以在独立目录试用。对照基线为 libheif 1.23.7。466 个稳定导出都有逐项验证范围，仍有配置、工具和上游测试缺口。候选包仅供测试，请保留系统共享库。

按每个文件、平台和 CPU 数分别判定，**HEIC 搭配 libde265-rs 有 35/36 项同时达标，保留 libde265 时为 0/36 项。AVIF 为 0/16 项**。目标是整体解码速度至少为原版的 2 倍，整进程峰值 RSS 至少下降 30%。

## 1. 接口与公共样本

[原生双架构验收](https://github.com/lgdu/libheif-rs/actions/runs/52057834948)在 Ubuntu 24.04 上分别从源码构建 libde265 1.1.3 和 libheif 1.23.7。对照程序使用上游头文件，在独立进程内切换动态库。程序先检查实际加载的库，再对同一输入核对字段、错误码和像素。C++ 客户端使用原版包装类以及包装类尚未覆盖的 C 调用。部分用例使用启用插件和非压缩图像的上游构建。

| 阶段 | 本批符号 | 每架构场景 | 对照记录 | 关键行为 |
|---|---:|---:|---:|---|
| [P13.6](p136.zh-CN.md) | 69 | 15 | 342 | 外置 AOM 解码后的裁剪、旋转和镜像，颜色与 Alpha，引用蒙版和失败后重新写出 |
| [P13.7](p137.zh-CN.md) | 71 | 11 | 1,174 | 平面和旧句柄生命周期，混合 HEVC/AV1 缩略图和辅助图，先写元数据，既有静图关系编辑 |
| [P13.8](p138.zh-CN.md) | 69 | 6 | 373 | 流式读取、资源边界、元数据、插件上下文、TAI 和 OMAF 共存、图块 |
| 合计 | 209 | 32 | 1,889 | 两个平台的[实际调用](p13-final-calls.csv)与[结果](p13-final-results.csv)逐行相同 |

[逐项审查表](p13-final-review.csv)列出函数、源码位置和边界。[运行脚本](../benchmarks/c-api/p13_final.py)要求每个函数在 C11 和 C++17 下都实际执行，核对两端命中的用例。记录数按场景和输出行去重，同一行在多种组合通过只记一次。[前 257 项](p135-review.zh-CN.md)仍按原来的验证范围统计。稳定符号包含 465 个函数和 1 个数据符号。

| 每架构 [主图对照](c-read.csv) | 输入 | 共同解出且逐像素一致 | 双方拒读 | 仅 Rust 解出 | 仅原版解出 |
|---|---:|---:|---:|---:|---:|
| 公开 HEIC | 106 | 103 | 3 | 0 | 0 |
| 官方 AVIF | 251 | 247 | 3 | 1 | 0 |
| 合计 | 357 | 350 | 6 | 1 | 0 |

- [头部和句柄](p135-public.csv)有 356/357 份一致。截断输入 `broken-truncated.heic` 在 Rust 读入时被拒绝，原版到解码时才拒绝。保留提前检查。仅 Rust 解出的是 `quebec_3layer_op2.avif`，缺少同文件的原版像素对照，未计入 350。
- [动画帧](c-sequences-public.csv)单独核对 HEIC 24 帧和 AVIF 95 帧，119 帧的原生像素与时长一致。另验安装版和[命令行](p13-cli-public.csv)。本文不将 357 份静图检查等同于逐帧播放全部动画。
- [编码](p13-quality.csv)在每个平台分别检查 HEIC、AVIF 各 21 组合成输入和 8 组公开输入。58/58 组读回像素、PSNR、最大误差、媒体载荷和整个文件字节均一致。这个结论限定于该表的编码设置。编码耗时和内存不设门槛。
- **写端差异**　在上述 58 项之外，[P13.6 外置 AOM](p13-final-results.csv)中，两个写端生成的文件有不同的 Y 和 RGBA 摘要，Cb、Cr 和 Alpha 一致。P13.8 中 Rust 保留通用 URI 类型标签，原版省略，载荷相同。两套库读取同一个文件的结果一致。

## 2. 安装、插件与原版测试

| 检查 | 每架构证据 |
|---|---|
| [构建安装](p13-presets.csv) | 五个预设、五种外置模块、七个工具和一个别名。两种测试预设执行 CTest。静态库用 `pkg-config --static` 链接，检查客户端没有依赖 `libheif.so`。 |
| [独立蒙版](p13-mask.csv) | 67×23 的 8 位独立 `mski`，核对全部 1,541 个像素。原版、release、release-noplugins 和静态库各用 C 与 C++ 写读，8×8 共 64 项。 |
| [外置插件](p139-plugins.zh-CN.md) | 另写直接调用 libaom 的 v5 和 v6 AV1 解码插件。[8 组像素和 4 组异常](p13-plugin.csv)通过。缺少旧 `new_decoder` 的插件可以枚举，解码返回 `11/6003`，不创建实例。 |
| [命令行组合](../benchmarks/c-api/package_cli.py) | `heif-dec` 严格模式，HEIC 使用 libde265，AVIF 使用 dav1d。图块和编解码线程同时取 1 或 2，PNG 压缩级别取 0 或 9，交叉两个写端和两个读端共 32 次。每组输出 PNG 相同。 |
| [序列和传感器](p1310-boundaries.zh-CN.md) | 28 条 C 对照，包括 1,024 个变长元数据样本、连续 48/49/50 次空输出、HEIC、AVIF 及非压缩 `unci` 的传感器表。另从工作区复核 22 条音频、分片拒绝、相机与序列测试。 |
| [原版 Catch2](p13-catch.csv) | [直接编译](../benchmarks/c-api/upstream_cases.py) 8 套上游测试源文件，26 例在原版和 Rust 均通过。同构、无变换的独立非压缩 Grid 保留原始像素，覆盖右边和底部非完整图块。 |

修正了 `unci` 写入和解码丢失偏振、坏点与非均匀性校正表的问题。测试覆盖分量编号归并、无滤镜标记、坏行、坏列、坐标、增益和偏移。HEIC 和 AVIF 在两端均不保留这三类表。分片回退测试验证拒绝行为，不提供分片播放。

[上游 548 条声明](compatibility/test-cases.csv)中 261 条已有完整 Rust 等价测试。直接通过的 26 例中 8 例与这 261 条重叠，新增 18 条独立证据，去重后为 **279 条**。剩下 269 条含 49 条部分移植、218 条未在 Rust 上运行、2 条上游停用。条件分支按实际构建运行，默认未打开的头部压缩等选项不据此宣称覆盖。

## 3. 自持机 RGB8 整体解码

| Rust 组合 | 架构 | 逻辑 CPU | 输入数 | 速度比 | RSS 降幅 | 速度达标 | 峰值达标 | 同时达标 |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| HEIC + libde265-rs | ARM64 | 1 | 10 | 3.178× | 36.37% | 10 | 10 | 10 |
| HEIC + libde265-rs | ARM64 | 2 | 8 | 3.524× | 35.00% | 8 | 8 | 8 |
| HEIC + libde265-rs | x86-64 | 1 | 10 | 2.879× | 33.52% | 10 | 10 | 10 |
| HEIC + libde265-rs | x86-64 | 2 | 8 | 3.434× | 32.62% | 8 | 7 | 7 |
| AVIF + dav1d | ARM64 | 1 | 4 | 1.231× | 36.92% | 0 | 3 | 0 |
| AVIF + dav1d | ARM64 | 2 | 4 | 1.399× | 44.13% | 0 | 3 | 0 |
| AVIF + dav1d | x86-64 | 1 | 4 | 0.852× | 34.16% | 0 | 3 | 0 |
| AVIF + dav1d | x86-64 | 2 | 4 | 0.912× | 41.55% | 0 | 3 | 0 |
| HEIC + libde265 | ARM64 | 1 | 10 | 1.245× | 28.97% | 0 | 6 | 0 |
| HEIC + libde265 | ARM64 | 2 | 8 | 1.381× | 30.17% | 1 | 6 | 0 |
| HEIC + libde265 | x86-64 | 1 | 10 | 1.436× | 27.70% | 1 | 6 | 0 |
| HEIC + libde265 | x86-64 | 2 | 8 | 1.658× | 28.52% | 1 | 5 | 0 |

[逐图数据](p13-decode.csv)给出每项的尺寸、位深、RGB 摘要、中位耗时和峰值 KiB。[汇总](p13-decode-summary.csv)与[12 次原始读数](p13-trials.csv)可分别复核。各解码组合在同一输入上的 RGB8 完全相符，两种架构与 CPU 预算之间的像素摘要也一致。

- **HEIC** 的原有集合为 27/28，新增两份保留图为 8/8。仅 x86-64 双核 `checker-1024` 未同时达标。速度为 2.992×，峰值从 13,024 降到 9,128 KiB，下降 29.914%，比达标所允许的峰值高 11.2 KiB。
- **AVIF** 有 0/16 项达到耗时目标，12/16 项达到峰值目标。网格保留图 `pitm` 的峰值降幅范围是 19.72% 至 28.75%。x86-64 的 8 项中有 6 项比原版慢。应单独测量 dav1d 调用、线程设置、色彩转换与写入，当前数据只给出端到端结果。
- **复测波动**　[首轮 6bd87cd](p13-first/p13-decode-summary.csv)中，HEIC 搭配 libde265-rs 为 35/36，AVIF 为 0/16。x86-64 双核 `checker-1024` 从 12,968 降至 9,088 KiB，下降 29.9198%，距门槛仅约 11 KiB。保留[首轮逐图数据](p13-first/p13-decode.csv)和[原始读数](p13-first/p13-trials.csv)。两轮独立展示，临界结果需跨批观察。在归档后的仓库运行 `python3 -m unittest discover -s benchmarks/heic-public` 可直接从两轮匿名 CSV 重算全部对照。

### 输入与计量

- [原有输入](../benchmarks/heic-public/README.md#inputs)含 2 张独立 HEIC 和 6 张 Grid。后者包括 iPhone 24 MP 和 48 MP。另从 pillow_heif 引入 `pug` 和 `image_large` 两张 Grid 作为保留输入。独立 HEIC 沿用单核口径，不增加双核重复行。8 张网格图各跑单核和双核，每台机器共 18 项。
- AVIF 覆盖 8 位和 10 位的 Fox、4:4:4 的 Cosmos 和保留输入 `pitm` 网格。四张各跑单核和双核，每机 8 项。公共输入按[固定提交与 SHA-256](../benchmarks/heic-public/holdout.py)取样。保留输入在本轮前未参与调优。没有因未达标而删样。
- HEIC 基线是 libheif 1.23.7 + libde265 1.1.3。Rust 分别链接同一份 libde265 和 [libde265-rs v0.1.2 正式 SDK](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)。两组共享同一 Rust 可执行文件。AVIF 两端使用同一份 [dav1d 1.0.0](../benchmarks/heic-public/dav1d.sh)。[构建脚本](../benchmarks/heic-public/build-perf.sh)禁用原版浮点乘加融合，避免逐像素差异。历史 README 图使用较早构建和较小输入集，单列保留。
- 两台 Linux 自持机分别为 ARM64 Neoverse N1 和 x86-64 AMD EPYC。Rust 1.85.0。每个进程绑定 1 或 2 个逻辑 CPU。计时从文件已在内存开始，到完整 RGB8 主图可用为止，包含容器、原生解码、图块拼接、变换和色彩转换。进程峰值 RSS 含输入、解码器、输出和运行时。文件读取、进程启动和导出校验像素不计时。未请求 HDR 合成。
- 每种组合先核对 RGB8 尺寸和可见像素，再预热 2 次，使用 12 个独立进程交错实测。耗时取中位数，峰值取 12 次最大值。每张图的时间比为原版耗时除以 Rust 耗时。RSS 降幅为 1 减去 Rust 峰值与原版峰值之比。汇总分别对速度比和峰值比取几何平均，逐图用未舍入值判断。每轮共 1,680 次正式测量。
- [运行版本和动态库摘要](p13-benchmark-builds.csv)分开记录。自持机运行的是 Rust 原生解码程序，下面的 C 动态库包另用原生 libde265 验收。不能把换用 libde265-rs 的整栈收益归给容器层或候选动态库。

## 4. 验收结论与分发限制

- [双平台结果](p13-final.csv)、[CI](https://github.com/lgdu/libheif-rs/actions/runs/52057835483)对应候选提交。[ARM64 条件测试](https://github.com/lgdu/libheif-rs/actions/runs/52057206669)和自持机复测使用 [7cdefee](https://github.com/lgdu/libheif-rs/tree/7cdefee1071654bf7db9c9ca3e81dc5323ccdd28)。[两个提交](https://github.com/lgdu/libheif-rs/compare/7cdefee...7d79f85)仅有 C 测试客户端中单帧的时间基不同，Rust 库、条件用例和性能程序相同。x86-64 通过 1,083 项常规测试，ARM64 通过 1,085 项，另各通过 64 项条件测试。 [x86-64](p13-conditional.csv) 与 [ARM64](p13-conditional-arm64.csv) 在相应机器上运行 AVX2 和 NEON，另见保留原版默认与标量分派差异的 [VVC 对照](p13-vvc-arm64.csv)。
- [候选包](p13-candidates.csv)含原版头文件、动态库、可重定位的 pkg-config 文件、构建版本、依赖摘要、许可证和 C 示例。在新目录解包并校验 SHA-256 后，以该目录重新编译和运行蒙版客户端，确认加载路径。C 候选库由 Rust 1.101.0 构建，验证时使用 libde265 1.1.3、libaom 3.8.2、dav1d 1.4.1 和 x265 3.5。依赖动态库单独安装。仅用于隔离目录，先核对 `NEEDED`，不要覆盖系统库。对应[源码](https://github.com/lgdu/libheif-rs/tree/7d79f85749536697f30890d781b2fe8917849e98)与依赖锁文件一同保存。
- [未决清单](p13-outstanding.csv)按表列出 21 个扩展与实验声明、187 个配置、145 个命令行项、269 条测试声明及 117 条测试细节。断言、声明和配置之间存在重叠。249 个配置中 62 个已验证、144 个部分实现、43 个未实现。168 个 CLI 拼写中 23 项有完整语义证据，145 项有部分证据。开发配置可识别全部 168 个拼写，稳定配置可识别 159 项。
- [总体功能](compatibility/features.csv)共 145 项，49 项实现（其中 2 项仍有可复现差异）、91 项部分实现、5 项未实现。额外风险包括任意插件和多后端组合、通用音轨写出、长序列资源上限、实验性图块与金字塔、图形工具和非 Linux 平台。下一批优先级见[路线图](roadmap.zh-CN.md)。

## 5. 复核方法

[原生步骤](release.zh-CN.md)与[双平台工作流](../.github/workflows/p13-linux.yml)覆盖安装、客户端、公开样本和重定位。分别下载两套 `reports-*` 到同一个目录，保持子目录名。离线结果压缩包内的候选结果位于 `7d79f85/`，首轮位于 `6bd87cd/`。在解压目录用 `sha256sum -c SHA256SUMS` 核验压缩包内容。将 `reports` 设为解压后 `7d79f85` 目录的绝对路径，`result` 设为新的空目录。从项目根目录对照[表格校验清单](p13-evidence.csv)并独立重算。

```sh
python3 benchmarks/c-api/release_report.py "$reports" --output "$result"
for suite in package_cli p134 p135 p13_final; do
    python3 "benchmarks/c-api/$suite.py" --compare "$reports" --output "$result"
done
diff -rq "$reports/linux-summary" "$result"
```

[自持机复跑](../benchmarks/heic-public/README.md#p13-acceptance)要求相同的附加输入与依赖。[原始读数](p13-trials.csv)只含匿名标签、版本分组、耗时和峰值，公开仓库不存原图。
