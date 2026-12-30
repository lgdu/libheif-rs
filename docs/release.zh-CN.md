# P13 Linux 发布前验收

[v0.2.0](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0) 为四个平台提供动态库和静态库。[Ubuntu 24.04 x86-64 与 ARM64](../tools/release/README.md) 默认加载随包的 libde265-rs v0.1.2。[macOS ARM64 与 Windows x86-64 MinGW](../tools/release/native.md) 使用系统安装的编解码器。以下保留 P13 使用原版 libde265 的历史记录。

本轮覆盖 Linux x86-64 和 ARM64 的 C 接口、可选插件、构建安装、命令行工具、公开样本和 Rust 条件测试。[P13.6 至 P13.12 候选验收](p13-final.zh-CN.md)汇总最新双平台结果、保留集和发布限制，当时尚未发布正式版本。[接口矩阵](compatibility/api.csv)按表内范围验证了 466 个稳定符号。下文保留早期基线和 [P13.4](p134-review.zh-CN.md)、[P13.5](p135-review.zh-CN.md) 的历史测量。未导出的 17 项扩展声明和 4 项实验声明另列。

## 构建与安装

[P13.3 使用说明和对照范围](p13-packaging.zh-CN.md)列出[五个预设](p13-presets.csv)的依赖和安装命令。[P13.4 双平台复测](https://github.com/lgdu/libheif-rs/actions/runs/52043694973)将 C 客户端接到安装并自动加载模块的 release 版，再验 357 份主图。安装结果与下表相同。[命令行回归](p13-cli-public.csv)另验 357 份头信息和 351 份原生平面输出。工具的稳定预设与开发预设分别有 [25 组](p13-commands.csv)和 [5 组](p13-metadata.csv)对照。两套配置的选项识别和完整操作分开记账。下列性能表保留 P13.1 的测量环境和数值。

## 原生客户端

[GitHub Actions 原生双平台运行](https://github.com/lgdu/libheif-rs/actions/runs/52043694973)使用提交 [a3eb145](https://github.com/lgdu/libheif-rs/tree/a3eb145b2d566944f91ae1a93ad6fcfdc8c70d74)、Ubuntu 24.04、libheif 1.23.7 和 libde265 1.1.3。在每个平台用上游头文件编译一次客户端，再逐进程切换动态库。[结果表](p13-native.csv)只汇总本轮执行的检查。

| 每个平台分别验收 | ARM64 | x86-64 |
|---|---:|---:|
| 匹配的公开符号 | 466 / 466 | 466 / 466 |
| C 接口 Rust 单元测试 | 40 / 40 | 40 / 40 |
| 其中结构布局检查 | 12 | 12 |
| HEIC 主图像素一致 / 总数 | 103 / 106 | 103 / 106 |
| AVIF 主图像素一致 / 总数 | 247 / 251 | 247 / 251 |
| 双方拒读 | 6 | 6 |
| 仅 Rust 可读 | 1 | 1 |
| 公开动画帧的 YUV 和时长一致 | 119 / 119 | 119 / 119 |
| [C 接口复核](p13-review.csv)两套库均被同一客户端调用 | 369 / 369 | 369 / 369 |
| 轨道和编辑列表 | 96 组，512 帧 | 96 组，512 帧 |
| 外置 AOM 颜色转换 | 272 / 272 | 272 / 272 |
| 资源边界 | 46 / 46 | 46 / 46 |
| C++ 参数及错误处理观察值 | 78 / 78 | 78 / 78 |

- [ABI 探针](../benchmarks/c-api/abi.py)先检查 ELF64、小端、机器类型与 SONAME，再核对 465 个函数和 1 个数据符号的名称、类型、绑定、可见性及数据大小。C 编译器和 libclang 交叉检查[布局](c-abi-layout.csv)。两边缺项、多项或加载了错误的动态库都会失败。
- [主图明细](c-read.csv)沿用 6 个 HEIC 公开来源及两个 AOMediaCodec 仓库的摘要清单。双方共同读出的 350 份主图全部一致，包含 3 份 HEIC、3 份 AVIF 的共同拒读另计。仅 Rust 解码的文件为 `quebec_3layer_op2.avif`。[119 帧](c-sequences-public.csv)和主图分开统计。
- 两种架构均运行原版 C、C++ 客户端，Go 和 Node-API 绑定，以及开启非压缩图像、动态加载的第二套 libheif 配置。对照[非压缩用例](c-optional.csv)和[上游 AV1 编解码插件](c-plugins.csv)。浏览器 WebAssembly、其他系统和全部第三方插件仍需独立验证。

### 颜色舍入

[第一次 ARM64 运行](https://github.com/lgdu/libheif-rs/actions/runs/52026298808)在原版的 reader 用例遇到跨架构像素摘要差异。用原版 `examples/example.heic` 单独重编 `yuv2rgb.cc`，其他目标文件和解码器保持相同。允许融合乘加时，两种架构都复现了该差异。[实测](p13-rounding.csv)均为 3,279,360 个通道值中 35 个变化，最大相差 1 级。

双平台 C 接口对照给原版指定 `-ffp-contract=off`，和 Rust 一样对乘与加分别舍入。逐像素检查仍要求完全相等。融合乘加的结果单独保留，未把任意默认编译选项列为逐字节兼容。下文自持机独立 HEIC 基准沿用其原有编译参数。

## HEIC 整体解码与峰值内存

两台自持机使用提交 [5e09f76](https://github.com/lgdu/libheif-rs/tree/5e09f76fa30a2f3c2d0bcc9c40fc479d10a29a8b)，基准直接调用 Rust 接口。相同主机、样本和 CPU 数上的 libheif 1.23.7 + libde265 1.1.3 为基线。4 张公开网格、2 张 iPhone 实拍及 2 张非网格图均测单核，6 张网格另测双核。两种架构和三种组合的可见 RGB8 像素一致。每组预热 2 次，再测 12 次。耗时取中位数，内存取独立进程最大 RSS，含输入、解码器与输出。表中是逐文件比值的几何平均，达标数按未取整的单个样本计算。

| 自持机 | CPU | Rust + 原生 libde265 速度 / RSS | Rust + libde265-rs v0.1.2 速度 / RSS | 后者同时达标 |
|---|---:|---:|---:|---:|
| ARM64 | 1 | 1.30× / −27.5% | 3.18× / −36.3% | 8 / 8 |
| ARM64 | 2 | 1.44× / −29.6% | 3.50× / −35.1% | 6 / 6 |
| x86-64 | 1 | 1.50× / −26.2% | 2.87× / −33.3% | 8 / 8 |
| x86-64 | 2 | 1.71× / −27.7% | 3.43× / −32.4% | 5 / 6 |

[逐项原数值](../benchmarks/heic-public/rgb8.csv)显示，沿用原生 libde265 时同时达标 0/28。搭配正式版 libde265-rs 时为 27/28。x86-64 双核 `checker-1024` 加速 3.02×，峰值从 12,852 KiB 降至 9,072 KiB，下降 29.4%，高于 30% 降幅对应的上限约 76 KiB。[前一轮](../benchmarks/heic-public/rgb8-1e2ddeb.csv)这项下降 30.5%。保留两轮结果，暂不能单凭这次波动判断回退来源。私有调度只回传匿名测量值，原图未入库。

## HEIC 和 AVIF 的 C 接口对照

下表在 **GitHub 托管原生机器** 运行，同一可执行文件加载两套库，HEIC 使用同一份 libde265，AVIF 使用同一份 dav1d。每种格式 4 张公开图，同图在 1、2 个逻辑 CPU 的预算下各测一次。计时从内存已有输入、创建上下文开始，到获得 RGB8 平面为止。先比对像素，再交错运行 2 次预热和 12 次正式测量。内存与耗时的汇总规则同上。双核列表示 CPU 预算，实际并行度仍取决于解码器和图块。托管机数字适合本轮诊断，不能和自持机合并。

| 平台 | 格式 | 单核速度 / RSS | 双核速度 / RSS |
|---|---|---:|---:|
| ARM64 | HEIC | 1.15× / −12.2% | 1.16× / −10.5% |
| ARM64 | AVIF | 1.18× / −10.9% | 1.18× / −20.0% |
| x86-64 | HEIC | 1.17× / −6.4% | 1.17× / −3.8% |
| x86-64 | AVIF | 1.30× / −2.6% | 1.33× / −12.6% |

[32 项](p13-rgb8.csv)均未达到 2×，仅 1 项 RSS 下降至少 30%。以上测量包含原生编解码器及输出，不能用来推断单独容器代码的提升比例。

### 编码质量和文件大小

[两平台编码结果](p13-quality.csv)各 58 组。两种格式各有 21 组合成输入、8 组公开输入。双方用同一台机器上的 x265 或 libaom，比较文件、`mdat`、解码像素、PSNR 和最大误差，验证 C 与 C++ 双向读回和回调写出。每个平台内部 58 组文件字节、读回像素及质量指标均一致。每个平台 8 份公开输入编码后的 HEIC 合计 1,120,548 字节，AVIF 合计 503,601 字节。编解码器版本会影响跨环境字节流。编码耗时与内存不作为本轮门槛。

## 插件自动发现

直接使用 Cargo 的默认构建只支持显式装载。CMake 的 `release` 预设默认自动发现。需要在 Cargo 开启自动发现时使用以下构建方式。只指定受信任的本机插件目录，扫描会执行原生代码。

```sh
LIBHEIF_PLUGIN_DIRECTORY=/opt/heif/plugins cargo build --locked --release -p heif-capi --features plugin-discovery
```

`LIBHEIF_PLUGIN_DIRECTORY` 在编译时设置默认目录，未设置时为 `/usr/local/lib/libheif`。运行时用 `LIBHEIF_PLUGIN_PATH` 覆盖，按冒号分隔，空目录项不扫描。Linux 安全执行模式跳过自动发现。首次 `heif_init`、首次创建上下文或查询描述符时触发，最后一个使用者释放后可重新扫描。

[原版对照](c-discovery.csv)检查多目录、配对与嵌套释放、两种隐式入口、错误 `11/6000`、重试和八线程初始化。Rust 控制另验默认构建不扫描、失败时只撤销本轮加载，保留先前显式注册。P13.3 在两个平台额外检查安装后的默认目录、独立打包路径与运行时覆盖。上游未保证失败后的注册集合，回滚行为单独记录。

## 复跑与证据

1. [手动工作流](../.github/workflows/p13-linux.yml)启用 `public_samples` 时在两种架构分别运行 `reference`、`clients`、`optional`、`public`、`review`、`rgb8`、`package`。上传测试输出、CSV 和[候选开发包](p13-candidates.csv)。下载同一成功运行的两个 `reports-*` 目录后运行以下命令。脚本拒绝缺失表项、重复样本、错误架构或像素变化。

```sh
python3 benchmarks/c-api/release_report.py target/reports --output target/summary
python3 benchmarks/c-api/package_cli.py --compare target/reports --output target/summary
python3 benchmarks/c-api/p134.py --compare target/reports --output target/summary
python3 benchmarks/c-api/p135.py --compare target/reports --output target/summary
python3 benchmarks/c-api/p13_final.py --compare target/reports --output target/summary
```

2. 本地可按工作流准备依赖，在仓库根目录按顺序执行 `bash benchmarks/c-api/native.sh 阶段名`。默认复用已校验的公开样本缓存，首次取样在 `public` 阶段设置 `DOWNLOAD_PUBLIC=1`。在 `package` 阶段设置 `REPLAY_PUBLIC=true` 以核对安装版。`rgb8` 的 x86-64 舍入对照需要 FMA 指令。自持机 HEIC 的独立构建和测量命令见[专用说明](../benchmarks/heic-public/README.md)。
3. P13.3 当时的[本地 x86-64](p13-conditional.csv)和[原生 ARM64](p13-conditional-arm64.csv)分别通过 1,075 和 1,077 项常规测试，并各自跑通 64 项条件测试。[ARM64 工作流](https://github.com/lgdu/libheif-rs/actions/runs/52035967722)另外保留 [VVdeC 3.3.0 默认分派差异](p13-vvc-arm64.csv)，验证方法见[条件测试说明](p13-packaging.zh-CN.md#arm64-条件测试)。按 crate、测试程序及用例名称逐项匹配，区分同名的 AVIF 和 HEIC 测试。这里的 64 项是 Rust 工作区的条件用例。上游 548 个用例仍按[各自验证状态](compatibility/test-cases.csv)统计。

[条件脚本](../tools/compatibility/conditional.sh)要求 Linux x86-64 AVX2 或 ARM64 NEON、Node、完整原生依赖、已缓存 Cargo 依赖及下列绝对路径。本地默认 `HEIF_CORPUS` 采用官方 Link-U 正常图片目录，ARM64 条件组使用 libheif 的 examples 目录。两者的完整公开回归由上面的原生工作流独立执行。`heic.fyi` 中的 `broken-ftyp.heic` 是故意破坏的文件头，仍在 357 份公开样本中按负例验收。此处的早期批次未测保留集。[P13.11](p13-final.zh-CN.md)新增保留输入，最新条件测试数也见该文。

| 输入 | 用途 |
|---|---|
| `LIBHEIF_TESTS`、`UNC_FIXTURES`、`P1110_FIXTURES` | 上游 tests 目录、非压缩和 P11.10 采集的输入 |
| `J2K_WORK`、`AVC_WORK`、`J2K_REFERENCE`、`J2K_EXTENDED_REFERENCE` | JPEG 2000、AVC 构建目录，普通及扩展 OpenJPH 参考程序 |
| `VVC_REFERENCE`、`AV1_PARAMETERS_REFERENCE`、`AV1_REFERENCE_LIB` | VVC 和 AV1 参考程序，含 rav1e、SVT-AV1 的参考库目录 |
| `VVC_SCALAR_REFERENCE` | ARM64 的 VVdeC 3.3.0 额外使用显式标量分派的参考程序，保留原版默认对照 |
| `HEIC_WASM`、`EIGHT_BIT_LIBS` | WebCodecs 桥文件和仅支持 8 位的 x265、libaom 目录列表 |

输入构建见 [P11](p11-plan.zh-CN.md) 和 [WebCodecs](../benchmarks/sequence/build-webcodecs.sh)。就绪后运行 `bash tools/compatibility/conditional.sh`，在输出目录读取 `conditional.csv`。脚本不会将素材复制到版本库。剩余的预设、命令行、平台和接口语义缺口见[开发计划](roadmap.zh-CN.md)。
