# 编码与解码的性能验收

**HEIC 和 AVIF 解码分别验收，目标为至少加速 2 倍、峰值内存降低 30%。** 编码只验收互操作性、画质和文件大小。历史报告保留编码时间和内存数据，相关优化另立专项。

- **核心解码**使用[原版基准程序](../benchmarks/libheif/)默认的 `--core-only`，排除原生解码器耗时，两端工作堆峰值均扣除最终有效输出。见[工作峰值定义与对照结果](working-memory.zh-CN.md)。
- **整栈解码**用于手机 HEIC 和 HDR 合成。计时从内存中的压缩文件到完整像素可用，峰值取整进程 RSS，包含输入、原生解码器和输出。逐图按平台和 CPU 预算分别判定。

[AVIF ISO 21496-1 增益图与 HDR 合成](avif-gain.zh-CN.md)分开报告 Grid 编码交叉回读、公开 AVIF 文件和 AOMedia 官方仓库回归。双平台计时使用 1 档显示余量的线性 BT.2020 RGB16 输出。

[ISO 增益图编码与封装](heic-gain-encode.zh-CN.md)按同一份底图和增益采样，比较原版和 Rust 写出的 HEIC。首次测量保留了编码和解码数据。当前[增益图解码与并发图块核验](heic-gain-fast.zh-CN.md)按整栈解码到线性 BT.2020 RGB16 的时间与进程峰值验收，编码独立核对互操作性、画质和文件大小。

[ICC 与 BT.2100 输出](heic-icc.zh-CN.md)比较整栈到线性 RGB16 或 PQ、HLG RGB10 的耗时与峰值 RSS。文件压缩和封装另做互操作检查。

[10 位 PQ 与 HLG 反向合成](heic-iso10.zh-CN.md)将实际编码的 10 位对照与 7 张手机实拍回归分组，另列 8 张无增益图的 10 位实拍解码检查。

[ISO 三通道非整数缩放、反向映射与备用原色](heic-iso-advanced.zh-CN.md)单独验收四个派生用例，和手机实拍回归使用相同的 1 档线性 BT.2020 RGB16 输出以及包含输出的整进程峰值 RSS。

[ARM64 NEON 与三通道跨色域合成](heic-neon.zh-CN.md)按架构分组，分别验收三组参数对照和单组参数实拍。逐图比较完整输出可用前的解码、合成耗时和整进程峰值 RSS。

[BT.2020 合成优化](heic-bt2020.zh-CN.md)复测同一批 19 张手机图。以 1 档显示余量输出线性 RGB16，分别报告原版对照、前后两版 Rust 耗时变化和合成条带微基准。

[ISO 显示输出与静态 HDR 属性](heic-display.zh-CN.md)对照 19 张手机样本和两张三通道对照图。默认保留底图原色和完整备用亮度余量。1 档线性 BT.2020 另行计分。两种模式均计整体耗时和完整进程峰值。

[华为实拍和三组参数对照](heic-huawei.zh-CN.md)沿用 HEIC 整体口径，计入原生解码、HDR 合成和完整输出。华为有效单组参数、外部曲线实验和标准三组参数对照分别验收。

[三通道合成优化复测](heic-rgb-fast.zh-CN.md)对上轮未达标的 5 张 OPPO 单独统计，另列全组 19 张 OPPO 和单张 ISO 三通道测试图。两次实验使用相同的对照程序，每次均重新测量对照和候选实现。各轮判定均依据当轮数据。

[三通道与国产手机 HDR 验收](heic-iso-rgb.zh-CN.md)沿用整条解码与合成路径的计时和峰值 RSS 口径。标准 ISO 三通道测试图、OPPO 私有 JPEG 增益图实拍和 ISO 单组参数实拍各自计分。OPPO 两端使用同一份 TurboJPEG。无效参数和缺少对应增益图的原图只列筛查结果。

[ISO 21496-1 实拍验收](heic-iso.zh-CN.md)用 iPhone 与 Galaxy HEIC 比较完整解码和 HDR 合成。计时从内存中的 HEIC 到线性 RGB16 可用，峰值 RSS 保留输入、解码器、中间缓冲和全部输出。先核对 `tmap` 引用与参数，再逐字节比对 Y8、RGB8 和 RGB16。单核和四核逐图验收。见[ISO 本地复测工具](../benchmarks/heic-iso/README.md)。

[Apple HDR 合成验收](heic-hdr.zh-CN.md)单独测量 HEIC 到线性 RGB16 的完整路径。对照为原版 libheif 与 libde265 解码主图、增益图，加上应用层 C++ 合成。Rust 组合直接在输出条带中应用增益。两个实现均计入 XMP 读取、插值、合成和完整输出内存。详见[本地复测工具](../benchmarks/heic-hdr/README.md)。

[iPhone 实拍 RGB8 主图验收](iphone-heic.zh-CN.md)、[HEIC Grid 实拍验收](heic-grid.zh-CN.md)与[接入 Grid 前的后端对照](heic-stack.zh-CN.md)单独统计整体解码。时间覆盖容器、HEVC 解码、拼接与颜色转换，完整进程峰值 RSS 包含输入、后端与输出像素。并行图块的原生调用可能重叠，无法直接用总耗时减去各线程原生调用之和。多图块并行仅报告整体结果。

下表列出完整操作的输入与输出边界。所有后端都照常执行，计时会逐次扣除原生 API 调用和调用方的工作。

| 方向 | 原版和 Rust 版的共同后端 | 计时输入 | 计时终点 |
| --- | --- | --- | --- |
| HEIC 编码 | x265 | 内存中的原始像素 | 编码器刷新结束，内存中有完整 HEIC 文件 |
| HEIC 解码 | libde265 | 内存中的 HEIC 文件 | 完整主图已按约定布局输出并应用所需变换 |
| AVIF 编码 | libaom | 内存中的原始像素 | 编码器刷新结束，内存中有完整 AVIF 文件 |
| AVIF 解码 | dav1d | 内存中的 AVIF 文件 | 完整主图已按约定布局输出并应用所需变换 |

## 先跑原版基准

在仓库根目录执行。以下示例使用 Ubuntu 24.04、Linux x86-64、GNU 链接器和 binutils、Python 3.10 以上版本、支持 C++20 的编译器，以及动态链接的四个原生库。只运行基准无需安装 Rust。

```sh
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config curl python3 \
  libx265-dev libde265-dev libaom-dev libdav1d-dev
benchmarks/libheif/build.sh
python3 benchmarks/libheif/run.py --synthetic 320x240 --warmup 0 --runs 1
```

构建脚本下载并校验[官方发布包](https://github.com/strukturag/libheif/releases/tag/v1.23.7)的 SHA-256，将 Release 库和测量程序放在 `target/libheif-bench/`。默认并行构建 4 个任务，内存受限时可用 `JOBS=2 benchmarks/libheif/build.sh`。四个适配器编入 libheif，关闭动态插件搜索。后端库来自本机，比较前请核对 `target/libheif-bench/heif-worker info`。dav1d 的实际版本见 `dav1d_runtime`。

### 对比 Rust 与原版的 HEIC、AVIF 解码

使用 Rust 1.85 或更新版本。换用新版解码基准后，先运行一次 `benchmarks/libheif/build.sh` 更新原版校验程序，再编译 Rust 测量程序。只测试 HEIC 时，可以使用 `cargo build --release --locked -p heif-heic --features bench --example heic-worker`。

```sh
cargo build --release --locked -p heif-heic -p heif-avif --features bench --examples
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --corpus /your/local/heic
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --corpus /your/local/avif
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --case avif-decode --synthetic 320x240
```

为保持 P2 命令的行为，`--compare-rust` 省略 `--case` 时仍只测 AVIF 解码。显式选择 HEIC 时读取 HEIC、HEIF、HIF 后缀的文件。选两项时按格式分别统计，使用本地目录时需要两种格式。合成图可选 `--pattern noise` 或 `--pattern limited`。后者在测量前用原版将渐变图编码成有限范围 BT.709。

两端核对原生解码库的实际版本，使用相同的线程数、CPU 集合和压缩文件。测试前逐字节核对 RGB8、原生平面有效字节和 NCLX。HEIC 和 AVIF 支持 Y8/Y10/Y12（单色）、I420/I010/I012（4:2:0）、I422/I210/I212（4:2:2）和 I444/I410/I412（4:4:4）。10 位及 12 位借用行按本机序读取，连续输出和校验流中每个小端 16 位字的低 10 位或低 12 位有效。逐图 `format`、`bit_depth` 和 `nclx` 字段记录实际格式。对照过程不将 4:4:4 降采样，也不截断 10 位或 12 位平面。计时和堆统计各用独立进程，逐轮切换原版和 Rust 的执行顺序。遇到不支持的图片、输出不同或版本不符，停止并返回错误。性能未达标时保留测量报告。

核心对照报告使用 `schema = 3`，默认 RGB8 单项的 `scope` 分别为 `heic-core-comparison` 或 `avif-core-comparison`，两项同时运行时为 `decode-core-comparison`。顶层 `measurements` 和 `summary` 是同期原版基线，`rust` 下的同名字段是 Rust 数据。查看 `comparison.heic-decode` 或 `comparison.avif-decode` 的 `speedup`、`peak_reduction_fraction`、`time_pass`、`heap_pass` 和 `passed`。以未舍入值判定。详见 [HEIC 解码报告](heic-decode.zh-CN.md)和 [AVIF 解码报告](avif-decode.zh-CN.md)。

### 对比 Rust 与原版的 HEIC 编码

构建原版后，在安装了 libde265、x265 开发包和 Rust 的机器上运行以下命令。每次只比较一条编码路径。使用本地 RGB 图片目录时需要 Pillow，使用 HEIC 或 AVIF 目录时，两端共用预解码得到的 RGB8。

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
cargo build --release --locked -p heif-heic --features bench,encode --example heic-encode-worker
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /your/local/rgb
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --corpus /your/local/heif
```

P6 起，小图可以直接使用 `--compare-rust`。请用 x265 build 199（3.5）或更新版本。Rust 和原版均按原始短边选择 CTU，短边小于 32 时用 16，小于 64 时用 32，其他尺寸用 64。旧版构建仍固定为 64，若完整文件不同，对照会停止。按既有基准设置，两端都使用 `medium`，上游插件未设参数时默认使用 `slow`。正式测量前，确认两端 x265 版本相同，并将计时和堆统计版本输出的完整 HEIC 分别与未插桩原版逐字节比较。两个文件都由 libheif/libde265 回读。另从原版解封装接口提取 HEVC 参数集和图像数据，用 FFmpeg 的原生 HEVC 解码器解码并取可见区域。核对尺寸、I420 有效像素、全范围 NCLX 1/13/6，再按共同输入计算 RGB8 画质。

查看 `scope = heic-encode-core-comparison`、`comparison.heic-encode` 和两端的 `measurements.heic-encode`。画质、体积和性能判定字段与下文 AVIF 编码一致。RGB8 有损路径的工作峰值计入填充后的 I420、码流副本和封装临时缓冲，排除最终 HEIC 文件的有效字节。见 [P5 常规尺寸报告](heic-encode.zh-CN.md)和 [P6 小图复测](p6.zh-CN.md)。

### 复测 P6 前三批功能

在上面的原版构建和依赖准备完成后，使用全新输出目录。按机器允许的逻辑 CPU 编号修改 `taskset`。需要 FFmpeg 的 libaom-av1 编码器，第二、三批还需要支持 10 位的 x265。

```sh
cargo build --release --locked -p heif-avif -p heif-heic --features bench,encode --examples
taskset -c 1 python3 benchmarks/libheif/p6.py --output bench-results/p6
taskset -c 1 python3 benchmarks/libheif/p6.py --suite second --tail-runs 101 --output bench-results/p6-depth
taskset -c 1 python3 benchmarks/libheif/p6.py --suite third --output bench-results/p6-planes
```

[P6 脚本](../benchmarks/libheif/p6.py)只用合成素材，按格式和尺寸分别运行两批。下述压缩文件准备流程适用于第一至三批的解码实验。生成 AVIF 时使用 FFmpeg/libaom 的 CRF 30，压缩文件通过 `--corpus` 交给解码器。JSON 里的 `quality=80` 只控制本项目的编码操作。输入清单和文件摘要保存在 `inputs.json`，逐项比值在 `summary.csv`，每项另保留原始 JSON。不要把本地真实样本混入该目录。

两种解码 crate 默认开启 `prefault`。Linux x86-64 在复制到新分配的输出缓冲区时批量准备可写页。10/12 位连续平面的门槛是每个缓冲区 64 KiB，8 位连续平面和 AVX2 RGB8 输出的门槛是 1 MiB。借用接口不申请输出缓冲区。HEIC HDR 的 RGB16 画布达到 16 MiB 时使用单独的零初始化分配，通常在缓冲区内的完整页面上请求 `MADV_HUGEPAGE`。三通道增益合成中，工作线程预算覆盖全部输出行带时跳过大页提示。所有相关输出像素写完后，用 `MADV_DONTNEED` 释放增益图中已消费的完整内部页，保留相邻行带双线性插值仍会读取的首尾行。系统可以忽略这一建议。工作线程在合成过程中写满输出，分配、页面首次写入与系统调用的耗时全部保留。受限环境若禁止 `madvise`，构建时加 `--no-default-features`，并保留显式的 `--features bench,encode`。需要比较特性开关时，请用不同的输出目录，并自行记录构建参数。

[第二批](p6-depth.zh-CN.md)的 HEIC 文件由 FFmpeg 生成 10 位 4:2:0 平面再交给原版 x265 插件编码。与[第一批](p6.zh-CN.md)一样，性能测量从内存文件到 RGB8，原生位深另做正确性验证。可选的 `--tail-runs 101` 只对 1080p AVIF 8 位 4:4:4 噪声图加测，逐轮 JSON 单独保存。`latency.csv` 按耗时升序取第 ⌈p × n⌉ 个值，p 为分位数，n 为轮数。它与 `summary` 中跨图统计的百分位数有不同含义。

[第三批](p6-planes.zh-CN.md)用单色与 4:2:2 的 8/10 位输入对照 RGB8，并对当时已支持的 7 种 10 位输入分别测两种原生平面接口。默认按顺序运行。可选 `--cpus 1,2,4` 将不同输入分配到指定的逻辑核并行运行。同一文件的每种输出、两端实现和两批复测固定在同一核。对比不同轮次前须核对亲和性和其他并发负载。

### 对照原生平面

使用 `--compare-rust` 并指定解码 `--case`，最多选择以下一种输出。省略输出选项时仍测 RGB8。

| 输出选项 | JSON 的 `settings.pixels` | Rust 解码终点 |
| --- | --- | --- |
| `--planar` | `planar` | `decode_planar` 返回自有、连续的有效平面，包含完整复制 |
| `--planar-into` | `planar-into` | `decode_planar_into` 把全部可见行写入调用方预分配的连续缓冲区 |
| `--borrowed` | `borrowed` | `with_decoded_planes` 将借用视图交给回调，读取尺寸与字节数，完成清理 |

原版直接返回带行距的原生平面，保留 NCLX，测到取得通道指针和行距为止。原版无额外打包。两端在测量之外逐行核对有效字节、格式、尺寸、位深和颜色信息，另比对 RGB8。原生平面的 `scope` 在 `-core-comparison` 之前增加 `-planar`、`-planar-into` 或 `-borrowed`。借用时 `output_bytes` 是可见字节数，Rust 的 `excluded_output_bytes` 为 0，`core_peak_bytes` 可以是 0。后端仍持有原生帧，调用方若复制或处理像素还需另外计算耗时和内存。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --planar --corpus /your/local/heic
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --borrowed --corpus /your/local/heic
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --planar --corpus /your/local/avif
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --borrowed --corpus /your/local/avif
```

### 复测第七批 12 位解码

[第七批](p6-12bit.zh-CN.md)对四种采样分别生成 1080p 渐变、噪声、有限范围输入、4K 渐变和 1921×1081 渐变。准备支持 12 位的 x265、libde265、dav1d 和带 libaom-av1 的 FFmpeg。更新原版工作程序和 Rust 工作程序后，使用一个新建输出目录。下面的 `--cpus` 仅分配不同文件，可根据机器调整或省略。

```sh
benchmarks/libheif/build.sh
cargo build --release --locked -p heif-heic -p heif-avif --features bench,encode --examples
python3 benchmarks/libheif/p6.py --suite seventh-decode --cpus 1,2,3,4 --output bench-results/p6-12bit
```

每张图分别测试 RGB8、独立平面、复用平面和借用行。第二批在同一核上反序测试各接口。结果共 40 个独立文件、320 项配对，`inputs.json` 保存文件摘要，`summary.csv` 的 `path` 区分接口。复用平面的准备成本与第六批同口径。判定时只统计库自身的耗时与堆峰值。

本地已有 12 位图时，按格式分目录，用上面的 `--corpus` 命令即可。省略平面选项测 RGB8，使用 `--planar-into` 测复用。原生布局和深度来自回读结果，无需指定 `--input-format`。第七批只测试解码。两种格式的 12 位原生平面编码已在[第八批](p6-encode12-wide.zh-CN.md)加入。

### 复测第六批缓冲区复用

[第六批](p6-buffers.zh-CN.md)对同一张图保留原来的接口，并单独测量复用接口。先按下节构建两个启用 `bench,encode` 的 Rust 工作程序。两套命令只使用合成数据。可选 `--cpus 1,2,3,4` 应换成本机允许的逻辑 CPU。每张图的两个接口固定在同一核，第二批交换顺序。

```sh
python3 benchmarks/libheif/p6.py --suite sixth-encode --output bench-results/p6-in-place
python3 benchmarks/libheif/p6.py --suite sixth-decode --output bench-results/p6-planar-into
```

本地输入可把同一条命令分别带上和去掉 `--in-place`，或在 `--planar-into` 和 `--planar` 之间切换。解码的 `--case` 可改为 `avif-decode`。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --in-place \
  --input-format yuv444p10le --raw-input /path/to/frame.yuv --size 641x361 --quality 80
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --planar-into --corpus /your/local/heic
```

`--in-place` 限 HEIC 原生单色或 YUV 编码。读取原始文件只填充内存中的可见区域，输入文件不会写回。工作程序为库调用预留补边容量，检查返回后输入向量已清空且原分配仍可用。`--planar-into` 根据原版实际回读的可见布局设置输出长度。两者都将容量和预先分配、写满缓冲区的耗时记入 Rust 每轮的 `caller_buffer_bytes`、`buffer_setup_ns`，由 `settings.buffer_mode` 标明模式。准备发生在操作计时前，不能再从 `core_ns` 扣除。

第六批 `summary.csv` 另外列出以下字段。

| 字段 | 口径 |
| --- | --- |
| `path` | `read-only` 与 `in-place` 对照编码，`planar` 与 `planar-into` 对照解码 |
| `caller_extra_bytes` | 原地编码只计多预留的补边空间，解码计整个调用方目标缓冲区 |
| `peak_with_extra_bytes` | 未扣输出的 `core_peak_bytes` 加上述额外空间。仅作诊断，排除原生库和两端共有的输入 |
| `buffer_setup_ms` | 新接口每轮在独立进程中分配并首次写入整个缓冲区的耗时中位数 |
| `core_with_setup_ms` | 每轮把准备耗时与核心耗时相加，再取中位数。未包含文件 I/O 或原生编解码器 |

旧接口没有额外调用方缓冲区，准备时间两列为空。该批次按核心统计，附加列可用于评估只处理一张图时的成本。若必须先复制只读图像才能交给原地接口，还要另算那份副本。

### 原生单色、YUV 与 RGB8 无损编码

[第四批](p6-encode.zh-CN.md)与[第五批](p6-native.zh-CN.md)使用合成图。第五批分别测量两种格式的单色、4:2:2 和 4:4:4 有损与无损编码，以及 HEIC 4:4:4 的 RGB8、连续平面和借用行解码。先构建原版基准和启用 `bench,encode` 的两个 Rust 编码器，安装 NumPy 和 FFmpeg。10 位需要后端支持该位深。下面的配对命令均可切换 `--case heic-encode` 和 `--case avif-encode`。

```sh
cargo build --release --locked -p heif-avif -p heif-heic --features bench,encode --examples
python3 benchmarks/libheif/p6.py --suite fourth --output bench-results/p6-encode
python3 benchmarks/libheif/p6.py --suite fifth-encode --output bench-results/p6-native
python3 benchmarks/libheif/p6.py --suite fifth-decode --output bench-results/p6-heic444
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode \
  --synthetic 641x361 --input-format yuv420p10le --quality 80
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode \
  --raw-input /path/to/frame.yuv --size 1920x1080 --input-format yuv422p10le --lossless
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode \
  --rgb-dir /path/to/rgb --lossless
```

- `--input-format` 支持 `gray`、`gray10le`、`yuv420p`、`yuv420p10le`、`yuv422p`、`yuv422p10le`、`yuv444p`、`yuv444p10le`。使用全范围 1/13/6 的单帧原始平面或合成图。单色只存 Y，彩色依次存 Y、U、V，无行填充。4:2:0 色度宽高均减半并向上取整，4:2:2 只缩减宽度，4:4:4 保留原尺寸。10 位每个样本占一个小端 16 位字，高六位为零。长度或有效位错误会中止本次测量。
- `--lossless` 和 `--quality` 互斥。无损编码对照要求回读与输入完全一致。RGB8 使用全范围 1/13/0 的 4:4:4 平面。用 `--corpus` 编码时比较的是预解码得到的 RGB8。要保留 10 位源样本，请提供原始 YUV 文件。
- 两份文件均由原版及 FFmpeg 解码并核对可见平面。单色只计 Y，原生 YUV 按所有样本计算 PSNR 和 SSIM，8 位峰值 255，10 位峰值 1023，8 × 8 窗口按各自平面的有效样本数加权。报告在 `reconstruction` 中另记 `pixel_format`、`max_abs_error` 和 `exact`，无损组增加 `lossless_pass`。
- 低质量 HEIC 4:4:4 在 libde265 和 FFmpeg 之间出现过色度差异。可单独运行 `python3 benchmarks/libheif/check_heic444.py --output bench-results/heic444.csv` 生成逐平面差异表。有差异时返回 1，正式基准仍会停止且不写入该次测量报告。
- 原版的 10 位字节序和范围检查随调用方输入填充扣除，Rust 在核心内验证。工作峰值包含 Rust 实际分配的补边、通道转换、对齐或字节序转换缓冲。总堆峰值另含完整输出。合成图之外的原始文件及报告仅留本地。

### 对比 Rust 与原版的 AVIF 编码

构建原版后，安装 NumPy 和带 `libaom-av1` 解码器的 FFmpeg。使用 RGB 图片目录时还需要 Pillow。保持两端 libaom 版本、RGB8 输入、线程、质量和 speed 6 一致。编码与解码分开运行。以下目录分别举例，按需选择一个输入源。

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
cargo build --release --locked -p heif-avif --features bench,encode --example avif-encode-worker
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --synthetic 1920x1080 --pattern noise
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgb-dir /your/local/rgb
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --corpus /your/local/heif
```

P4 采用更严格的整文件一致性条件。对每张图，原版与 Rust 的计时、堆统计版本分别与未插桩原版逐字节比对完整 AVIF。两端各自的文件均交给原版 libheif/dav1d 与 FFmpeg/libaom 解码，比对有效 I420 像素，检查图像尺寸和全范围 NCLX 1/13/6。随后用原版解码出的 RGB8 分别和共同输入计算 PSNR、SSIM。所有校验都在计时区外，任一不一致会停止本次测量。

报告使用 `scope = avif-encode-core-comparison`。原版和 Rust 的 `measurements.avif-encode` 各含逐图 `reconstruction`，记录完整文件字节数 `file_bytes`、RGB8 平方误差和 `squared_error`、`psnr_db` 及 `ssim`。零误差时 PSNR 为正无穷，JSON 用 `null` 表示。SSIM 使用互不重叠的 8 × 8 窗口、总体方差和协方差，按实际面积加权并平均三个颜色通道。详见 [AVIF 编码实测与复现](avif-encode.zh-CN.md)。

`comparison.avif-encode` 给出 `files_identical`、`quality_pass`、`size_pass`、`time_pass`、`heap_pass` 和总判定 `passed`。编码的性能字段和旧版总判定只用于历史对照。两端工作峰值均排除最终 AVIF 文件的有效字节，保留完整输出的生成时间。原版调用方写入接收缓冲区的时间和内存按既有口径排除。

### 单独核对带 Alpha 的 HEIC 和 AVIF

先按上文构建原版和带 `bench,encode` 的 Rust workers。使用 NumPy 计算颜色和透明度各自的 PSNR、SSIM 与最大误差。每次只指定一个方向，固定一个颜色线程。HEIC 透明通道编码沿用 x265 的自动调度。颜色与 Alpha 的原生调用时间均扣除，解码工作峰值扣除最终输出的颜色和 Alpha 有效字节，编码只扣最终容器的有效文件长度。详见[接口边界](p7-alpha.zh-CN.md)和[工作峰值对照](working-memory.zh-CN.md)。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgba --synthetic 129x97 --quality 80
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --rgba --synthetic 320x240 --pattern noise
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --alpha-plane yuv444p12le --synthetic 321x181 --lossless
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --alpha-plane yuv420p10le --synthetic 640x360 --planar-into
```

`--alpha-plane` 使用合成的原生颜色和同位深单色透明平面。解码默认返回两份独立输出。指定 `--planar-into` 时另记两份常驻缓冲总量 `caller_buffer_bytes` 和分配、写入时间之和 `buffer_setup_ns`。选择 `--borrowed` 只在回调内访问两张图，计时外逐字节校验全部可见行。

[P7 脚本](../benchmarks/libheif/p7.py)默认用两轮反序运行 112 项常规对照。`--hd` 独立运行 24 项 1080p 对照，限定 Q80 渐变图。[全量复测](alpha-full.zh-CN.md)合计 68 个配置，每个配置两批都通过才算达标。两种模式均可用 `--reuse-only` 筛选复用平面，或用 `--owned-alpha-only` 筛选[高位深独立平面解码](owned-alpha.zh-CN.md)（常规 16 项，1080p 4 项）。两个筛选参数互斥。自定义分配回调耗时计入核心，原生解码器直接写入输出时的耗时归入原生调用。输出目录内有逐项 JSON 和 `summary.csv`，需要选择不存在的新目录。

```sh
python3 benchmarks/libheif/p7.py --output target/alpha-standard
python3 benchmarks/libheif/p7.py --hd --output target/alpha-hd
```

本机使用 `--rgba --rgb-dir` 读非预乘 RGBA8 图像，需安装 Pillow。使用 `--rgba --corpus` 只解码已有透明文件，保留原有预乘状态，不传编码质量或无损选项。两者均不上传文件。逐图 JSON 仍包含图像尺寸和体积，应留在本地。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgba --rgb-dir /your/local/rgba
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --rgba --corpus /your/local/heic-alpha
```

### 选择一组输入

```sh
# 一张渐变与棋盘格合成图，四项都用默认轮数
python3 benchmarks/libheif/run.py --synthetic 1920x1080

# 本机目录中同时有 HEIC、AVIF，测四项
python3 benchmarks/libheif/run.py --corpus /your/local/corpus

# 只有 HEIC 时，选择其中两项。也可单选 --case avif-decode 等
python3 benchmarks/libheif/run.py --corpus /your/local/heic \
  --case heic-encode --case heic-decode

# 可选输入。给当前 Python 安装 Pillow，Ubuntu 系统包为 python3-pil
python3 benchmarks/libheif/run.py --rgb-dir /your/local/rgb
```

| 输入 | 两种编码器的共同输入 | 解码计时使用的文件 |
| --- | --- | --- |
| `--corpus` | 将目录中的每张主图预解码一次，取紧密排列的 RGB8 像素 | 各自的原始文件。按后缀将 HEIC、HEIF、HIF 交给 HEVC 后端，AVIF 交给 AV1 后端 |
| `--rgb-dir` | 用 Pillow 读取 RGB 模式的 JPEG、PNG、PPM，按 EXIF 方向整理为 RGB8 | 预先用各自的编码器生成固定文件 |
| `--synthetic WxH` | 默认生成确定性 RGB8 图案，配对编码可指定原生单色或 YUV 布局 | 同上 |
| `--raw-input` | 明确尺寸、位深和采样的单帧单色或 YUV 图像 | 仅用于配对编码 |

两种目录模式均只扫描第一层普通文件，按文件名排序，后缀不区分大小写，跳过符号链接。样本编号从 1 开始。若目录有 3 张 HEIC、2 张 AVIF，两项编码各测 5 张，两项解码分别测 3 张和 2 张。用 `--corpus` 测解码时需提供对应格式的原文件。缺少样本、格式错误或处理失败时命令返回非零，不写成功报告。

请按格式、位深与采样分别建目录，用 `--compare-rust --case heic-decode --corpus` 或 `--compare-rust --case avif-decode --corpus` 分开验收。目录输入的编码使用 RGB8，透明、动画及其他未支持格式另放。准备工作和编码结果的独立回读检查都在正式测量之外。回读校验可解码性、RGB8 布局和尺寸，完整的画质验收见第 3 节。

默认每张图每项预热 2 轮、正式测 7 轮，参数为 `--warmup 2 --runs 7 --threads 1 --quality 80`。RGB8 有损编码使用 4:2:0，RGB8 无损使用 4:4:4，原生输入保持指定的采样布局，x265 使用 medium、1 个帧线程，线程池为 none 或请求数减 1，libaom 使用 speed 6。解码启用严格模式和图像变换，关闭并行图块解码。`--threads` 是传给后端的线程设置，进程实际线程数可能不同。正式比较建议固定相同 CPU 集合，例如在允许使用 CPU 2 的主机上为命令加 `taskset -c 2`。如出现 NUMA 警告，先确认实际亲和性。

### 读取结果

终端按方向显示 `core ms`、`working B` 和 Rust 版的两项目标上限。编码行的上限只供历史对照。另列 `total heap B` 供诊断，并在 `excluded B` 显示每端扣除的有效输出字节数。样本扣除量不同时显示 `varies`，具体值见每轮 JSON。JSON 默认保存在 `bench-results/libheif-<UTC>.json`，也可用 `--output` 指定一个新文件。报告只使用样本编号，仍应将尺寸、字节数和机器信息留在本地。合成测试可通过 `python3 -m unittest discover -s benchmarks/libheif -v` 复现。

单独测量原版时，使用 **`schema = 3` 且 `scope = libheif-core`** 的报告制定核心预算。`--compare-rust` 也使用 v3。两者都标记 `settings.heap_metric = working_peak_bytes`。每个样本的 `runs` 包含成对的计时和内存结果，来自两次不同的进程执行。两次执行的输入、后端、质量参数、线程设置和输出要求完全相同。

| 字段 | 含义 |
| --- | --- |
| `core_ns` | 当轮完整耗时 `operation_ns` 减去原生 API 耗时 `native_ns`，再减去调用方填充输入与接收文件数据的 `caller_ns` |
| `core_peak_bytes` | 库直接申请且尚未释放的总堆字节数的最大值，保留库拥有的输出，用于诊断 |
| `output_bytes`、`excluded_output_bytes` | 逻辑输出长度、其中已计入库堆且需排除的有效字节数。借用和复用输出只在 Rust 端记后者为 0 |
| `working_peak_bytes` | 每次分配后，当前库堆减去此时存活的最终输出有效字节，再对全过程取最大值 |
| `allocations`、`native_calls` | 观测到的分配次数、最外层原生 API 调用次数，用于检查测量有效性 |
| `summary[方向]` | `core_total_ms` 为各图核心耗时中位数之和。`working_peak_bytes`、`core_peak_bytes` 分别取所有图、所有正式轮次的最大值，另列 MiB |
| `target_core_ms`、`target_working_peak_bytes` | 原版核心耗时的一半、原版工作峰值的 70% 向下取整到字节 |
| `p50_ms`、`p95_ms`、`slowest_sample` | 在各图核心耗时中位数上计算 P50、最近秩 P95 与最慢样本编号 |

P6、P7 的历史 CSV 用 `reference_` 和 `rust_` 区分两端。`*_peak_bytes` 保留原始总峰值，`*_working_peak_bytes` 参与判定，`*_excluded_output_bytes` 记录有效输出扣除量。`peak_reduction_fraction` 为工作峰值降幅。原版工作峰值为 0 时降幅为 `null`，Rust 也为 0 才通过内存目标。

旧版核心报告没有分配生命周期，不能从总峰值直接减去输出得到工作峰值。升级时重建原版和 Rust 两套程序并复测。旧的 `target_core_peak_bytes` 已移除。独立集合索引、整进程和直调后端诊断维持原口径。

## 1. 冻结正式对比实验

- 基线使用 [v1.23.7 的 Release 构建](https://github.com/strukturag/libheif/blob/v1.23.7/CMakePresets.json#L70-L97)，Rust 使用 `cargo build --release --locked`。记录提交、编译器、优化标志、CPU 指令集、系统、分配器、动态库实际版本、后端版本和设置。若本机原库版本不符，先构建固定版本，不能直接替代。
- 首轮以一台固定 Linux x86-64 CPU 主机为准，建议绑定 4 个物理核、单请求运行。单核、并行批处理与其他硬件分开报告。两端使用相同 CPU 集合和总线程预算。记录实际线程数，同时控制图块调度与后端线程。[上游线程和颜色参数](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_decoding.h#L34-L47)分属不同层。
- 先做 8 位 4:2:0 SDR 单图。建议每种格式覆盖 2、12、48 MP，每档至少 10 张，含照片、文字、纹理、渐变、噪声与奇数边长。提前锁定清单、生成器版本、随机种子、输入布局和主测编码参数。另留至少 20% 作为盲测样本。10 位、ICC/NCLX、透明通道、网格、裁剪和旋转独立分层，发布时写明覆盖范围。
- 每一对编码使用完全相同的像素、范围、采样、预设、质量控制、线程、输出元数据和色度下采样策略。每一对解码使用完全相同的文件和输出要求。8 位不透明主测统一 RGB8，带透明通道的组统一 RGBA8，10 位组使用能保留位深的布局。原版和 Rust 版都要完成相同的色彩处理，禁止单边关闭变换。
- 公开测试与私有样本分开报告。每轮保留脱敏的运行编号，并在本地关联输入清单、版本与参数。不要把原文件、文件名和本地日志加入仓库。参见[素材方案](corpus.zh-CN.md)。

## 2. 如何单独测量 libheif

[构建程序](../benchmarks/libheif/build_meter.py)从校验过的 v1.23.7 构建结果生成两个专用版本。原版库仍单独保留用于对照，四个原生编解码库保持原样。每次测量使用全新进程，初始化库、读入输入文件后才开始，内存输出就绪时结束，排除启动、文件 I/O、检查与事后销毁。

**计时版本**在四个插件的原生 API 调用处读取单调时钟，嵌套调用只扣一次。计入容器解析和封装、图片分配、颜色转换、布局变换、元数据处理以及插件自己执行的复制和整理。排除 x265、libde265、libaom、dav1d 的原生函数执行时间，以及驱动程序填充输入平面和写入外部接收缓冲区的时间。解码默认测 RGB8，显式选择平面时按相应接口计量。每个进程只处理一张图片，原生调用内部的线程随调用一起排除。线程调度波动和少量观测成本仍会影响结果。

**堆统计版本**复用原版目标文件，仅在 libheif 重新链接时记录它直接调用的 C/C++ 堆分配与释放。按申请大小维护当前存活集合，每次分配后更新峰值。包含 libheif 创建的编码输入平面、解码输出平面、码流副本、元数据和临时缓冲。原生库自己分配的对象与工作区、调用方原始输入与文件接收缓冲区、统计表、栈、代码页、分配器额外开销均排除。经原生 API 创建的缓冲按分配方归属。该指标是库直接申请的堆峰值，无法据此推断整个进程的物理内存降幅。取两个进程的 RSS 峰值相减没有同样的含义。

**工作峰值**只排除最终交付字节在对应分配存活期间占用的空间。原版记录分配事件，按返回平面或写出回调的地址和有效长度回放。Rust 在每个存活分配上记录它出现之前的峰值，按最终输出向量的分配顺序逐段扣除。Rust 统计表最多同时容纳 4,096 笔存活分配，超限、输出归属不符或统计异常都会终止该项。

- 解码只扣有效行，包括可见颜色和透明度。行距填充、裁剪掉的边缘、对齐余量和中间转换平面继续计入。Rust 借用的后端帧和调用方复用的缓冲区从未进入库堆，不再扣减。
- 编码只扣一次最终文件长度。原版标记写出回调收到的那份数据，Rust 标记返回向量的有效长度。码流、封装暂存、扩容旧副本和多余容量仍计入。独立输出的分配、写入与复制耗时仍计入核心时间。

1. 正式测量前，计时版本、堆统计版本均与未加统计的原版逐字节核对完整编码文件、RGB8 或原生平面的可见行。任一不一致、统计缺失或进程异常都会终止测试。借用视图的 Rust 分配次数与峰值可同时为零。
2. 每张图分别预热 2 轮并丢弃，正式测量 7 轮，逐轮轮换两个版本的执行顺序。耗时只取计时进程，堆峰值只取分配统计进程，避免记录指针的成本拖慢计时。
3. 对每个解码方向，令 T 为各图核心耗时中位值之和，M 为所有正式轮次中的最大工作堆字节数。验收要求 `T_原版 / T_Rust ≥ 2.00` 和 `M_Rust ≤ ⌊7 × M_原版 / 10⌋`。同一清单和配置下同时满足两个条件，按未舍入值判定，临界结果复测。
4. Rust 测量器须遵守相同的后端、分配归属、输入输出与生命周期约定。可以借用缓冲区，不能将等价工作移到调用方、原生库或计时区外以缩小数字。正式比较时交替两端顺序，单独验证输出质量与数据集覆盖。

## 3. 正确性和质量先于性能

| 检查 | 首轮通过条件 |
| --- | --- |
| 解码 | 逐样本匹配尺寸、方向、色彩信息、有效位深和透明通道。相同后端原始平面按有效像素逐字节比较，忽略行尾填充。RGB 转换默认逐像素相同，确有舍入差异需另列误差并先确认容差 |
| 编码 | 两端输出均可由原版和独立兼容解码器读取。校验采样、颜色、尺寸、透明与元数据约定。无损组在同一像素域要求完全一致。有损组建议在固定参考解码器下逐图比较，同一输入上 PSNR 下降 ≤ 0.1 dB、SSIM 下降 ≤ 0.001、完整文件体积增长 ≤ 1%。这些容差在测量前确定 |
| 对照 | 后端和配置一致。更换后端、硬件加速、低分辨率输出、流式模式和多请求吞吐均单独报告 |
| 可复现性 | 记录每个样本的轮次、结果、平台、依赖和配置标识。失败完整计数。正式发布前用保留集复跑相同实验 |

## 4. 保留的诊断工具

`--end-to-end` 只显示完整耗时和进程 RSS。`--compare-codecs` 提供[原版 RGB8、I420 和直调后端对照](codecs.zh-CN.md)。两者均不设性能目标。直调对照要求单幅 8 位不透明 4:2:0 主图，宽、高均为不小于 64 的偶数，且原生解码平面能与应用变换后的输出对齐。核心基准不受这些额外条件限制。

核心基准的首批合成图数据见[原版核心实测](core-baseline.zh-CN.md)。正式结果仍需要在本地同一套真实样本上同时运行原版和 Rust 版。
