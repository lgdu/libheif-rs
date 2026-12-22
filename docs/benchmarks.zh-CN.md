# 编码与解码的性能验收

[原版基准程序](../benchmarks/libheif/)已可在 Linux 上测量下列四条路径。当前只测上游 libheif v1.23.7。Rust 实现接通后，每行在**同一套配置**下同时验收时间、峰值内存和质量，四行都通过才可以宣称首版目标实现。

| 方向 | 原版和 Rust 版的共同后端 | 计时输入 | 计时终点 |
| --- | --- | --- | --- |
| HEIC 编码 | x265 | 内存中的原始像素 | 编码器刷新结束，内存中有完整 HEIC 文件 |
| HEIC 解码 | libde265 | 内存中的 HEIC 文件 | 完整主图已按约定布局输出并应用所需变换 |
| AVIF 编码 | libaom | 内存中的原始像素 | 编码器刷新结束，内存中有完整 AVIF 文件 |
| AVIF 解码 | dav1d | 内存中的 AVIF 文件 | 完整主图已按约定布局输出并应用所需变换 |

## 先跑原版基准

在仓库根目录执行。以下示例使用 Ubuntu 24.04、Python 3.10 以上和支持 C++20 的编译器。只运行基准无需安装 Rust。

```sh
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config curl python3 \
  libx265-dev libde265-dev libaom-dev libdav1d-dev
benchmarks/libheif/build.sh
python3 benchmarks/libheif/run.py --synthetic 320x240 --warmup 0 --runs 1
```

构建脚本下载并校验[官方发布包](https://github.com/strukturag/libheif/releases/tag/v1.23.7)的 SHA-256，将 Release 库和测量程序放在 `target/libheif-bench/`。默认并行构建 4 个任务，内存受限时可用 `JOBS=2 benchmarks/libheif/build.sh`。四个适配器编入 libheif，关闭动态插件搜索。后端库来自本机，比较前请核对 `target/libheif-bench/heif-worker info`。dav1d 的实际版本见 `dav1d_runtime`。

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
| `--synthetic WxH` | 生成版本为 `synthetic-v1` 的确定性 RGB8 图案 | 同上 |

两种目录模式均只扫描第一层普通文件，按文件名排序，后缀不区分大小写，跳过符号链接。样本编号从 1 开始。若目录有 3 张 HEIC、2 张 AVIF，两项编码各测 5 张，两项解码分别测 3 张和 2 张。用 `--corpus` 测解码时需提供对应格式的原文件。缺少样本、格式错误或处理失败时命令返回非零，不写成功报告。

首轮仅测 **8 位不透明主图**。请把 10 位、透明、动画等样本另放，按分辨率或特性分目录跑。准备工作和编码结果的独立回读检查都在正式测量之外。回读校验可解码性、RGB8 布局和尺寸，完整的画质验收见第 3 节。

默认每张图每项预热 2 轮、正式测 7 轮，参数为 `--warmup 2 --runs 7 --threads 1 --quality 80`。编码固定 4:2:0，x265 使用 medium、1 个帧线程，线程池为 none 或请求数减 1，libaom 使用 speed 6。解码启用严格模式和图像变换，关闭并行图块解码。`--threads` 是传给后端的线程设置，进程实际线程数可能不同。正式比较建议固定相同 CPU 集合，例如在允许使用 CPU 2 的主机上为命令加 `taskset -c 2`。如出现 NUMA 警告，先确认实际亲和性。

### 读取结果

终端按路径显示耗时和峰值。完整 JSON 默认保存到 `bench-results/libheif-<UTC>.json`，也可以用 `--output` 指定一个新文件。脚本不会覆盖已有报告。报告不含图片、EXIF、素材路径或文件名。版本、尺寸和字节数等信息仍请留在本机。

- `measurements` 按样本记录尺寸、输入字节数和每轮的 `elapsed_ns`、`peak_rss_kib`、`output_bytes`。编码输出按完整文件计，解码输出按有效 RGB8 字节计。
- `summary.total_ms` 为逐图耗时中位数之和。`p50_ms` 和 `p95_ms` 在各图中位数上计算，前者取中位数，后者取排序后第 ⌈0.95 × 样本数⌉ 项。`slowest_sample` 是最慢样本编号。`peak_rss_mib` 取所有正式轮次的最大值。
- `target_total_ms` 和 `target_peak_rss_mib` 分别是 Rust 版实现 2 倍速度和峰值降低 30% 所需的上限。两项都是按当前输入推算的预算。
- `benchmark_commit` 记录可用的 Git HEAD，未提交的修改需另行记录。`versions`、`system`、`settings`、`warnings` 用于核对依赖、主机、参数和调度异常。

每轮使用原生子进程，预读输入并初始化库后才开启单调时钟，计至内存输出完成。峰值 RSS 统计整个子进程，含输入、输出、库初始化及原生分配。Python 控制程序、准备码流和额外校验使用的内存不计入。GitHub 托管 CI 只运行合成数据的功能测试，可在本机用 `python3 -m unittest discover -s benchmarks/libheif -v` 复现。

## 1. 冻结正式对比实验

- 基线使用 [v1.23.7 的 Release 构建](https://github.com/strukturag/libheif/blob/v1.23.7/CMakePresets.json#L70-L97)，Rust 使用 `cargo build --release --locked`。记录提交、编译器、优化标志、CPU 指令集、系统、分配器、动态库实际版本、后端版本和设置。若本机原库版本不符，先构建固定版本，不能直接替代。
- 首轮以一台固定 Linux x86-64 CPU 主机为准，建议绑定 4 个物理核、单请求运行。单核、并行批处理与其他硬件分开报告。两端使用相同 CPU 集合和总线程预算。记录实际线程数，同时控制图块调度与后端线程。[上游线程和颜色参数](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_decoding.h#L34-L47)分属不同层。
- 先做 8 位 4:2:0 SDR 单图。建议每种格式覆盖 2、12、48 MP，每档至少 10 张，含照片、文字、纹理、渐变、噪声与奇数边长。提前锁定清单、生成器版本、随机种子、输入布局和主测编码参数。另留至少 20% 作为盲测样本。10 位、ICC/NCLX、透明通道、网格、裁剪和旋转独立分层，发布时写明覆盖范围。
- 每一对编码使用完全相同的像素、范围、采样、预设、质量控制、线程、输出元数据和色度下采样策略。每一对解码使用完全相同的文件和输出要求。8 位不透明主测统一 RGB8，带透明通道的组统一 RGBA8，10 位组使用能保留位深的布局。原版和 Rust 版都要完成相同的色彩处理，禁止单边关闭变换。
- 公开测试与私有样本分开报告。每轮保留脱敏的运行编号，并在本地关联输入清单、版本与参数。不要把原文件、文件名和本地日志加入仓库。参见[素材方案](corpus.zh-CN.md)。

## 2. 可复现的测量流程

1. 每个样本、实现和重复轮次都在全新的单任务子进程中执行。预先读入并实际访问所有输入页。计时排除文件 I/O、启动进程和额外校验。计时包含创建上下文、必要的输入适配、解析或封装、像素转换、编解码、后端刷新和结果写入。不要在计时外预转换或保留跨样本缓存。
2. 解码对照可用 `heif_context_read_from_memory_without_copy`，显式指定解码器和输出选项，再调用 `heif_decode_image`。编码对照选择指定编码器，以 `heif_context_encode_image` 和 `heif_context_write` 完成输出。用同一内存端点，不能把 JPEG / PNG 编解码开销算到某一边。
3. 质量检查在独立的校验运行中完成，确保性能子进程不存放参考图。输出结果必须实际生成，不能只读取标识或只保留指针。各进程使用单调时钟，父进程在 Linux 上读取 `wait4` 返回的 `ru_maxrss`，从 KiB 除以 1024 转为 MiB。记录完整进程高水位，包含原生分配、输入和输出。测量程序只使用进程内后端。
4. 每对样本先做 2 轮独立预热，正式测 7 轮并交替两端顺序。记录每轮完整时间和高水位。对每个样本分别取耗时中位值，按清单相加得到该实现的总耗时 T。对相同清单全部正式运行取最大 RSS 得到 M。同时报告单图 P50、P95、最差样本及不同分辨率结果。
5. 每条路径的**加速比**为 `T原版 / T新实现`，需 ≥ 2.00。**内存降幅**为 `1 − M新实现 / M原版`，需 ≥ 30%。按未舍入值判定。速度最快与内存最低的两组设置不能拼接。不同方向不能互相抵消。报告重复试验的不确定性，临界结果重测。任一有效样本被跳过、崩溃或失败都不能报通过。

## 3. 正确性和质量先于性能

| 检查 | 首轮通过条件 |
| --- | --- |
| 解码 | 逐样本匹配尺寸、方向、色彩信息、有效位深和透明通道。相同后端原始平面按有效像素逐字节比较，忽略行尾填充。RGB 转换默认逐像素相同，确有舍入差异需另列误差并先确认容差 |
| 编码 | 两端输出均可由原版和独立兼容解码器读取。校验采样、颜色、尺寸、透明与元数据约定。无损组在同一像素域要求完全一致。有损组建议在固定参考解码器下逐图比较，同一输入上 PSNR 下降 ≤ 0.1 dB、SSIM 下降 ≤ 0.001、完整文件体积增长 ≤ 1%。这些容差在测量前确定 |
| 对照 | 后端和配置一致。更换后端、硬件加速、低分辨率输出、流式模式和多请求吞吐均单独报告 |
| 可复现性 | 记录每个样本的轮次、结果、平台、依赖和配置标识。失败完整计数。正式发布前用保留集复跑相同实验 |

## 4. 如何定位差距

已支持[直调四个编解码器的对照实验](codecs.zh-CN.md)。更新代码后请重新执行 `benchmarks/libheif/build.sh`，再给上述任一输入命令加 `--compare-codecs`。对照模式要求单幅 8 位不透明 4:2:0 主图，宽、高均为不小于 64 的偶数，且原生解码平面能与应用变换后的输出对齐。默认 RGB8 基准不受这些附加条件限制。

分别记录容器读写、原生编解码、色彩转换、几何变换、复制和等待的耗时。用直接调用相同后端的实验估计无法消除的耗时和驻留内存，同时看实际时间线，避免重复计算并行区间。堆分析和采样剖析放在诊断运行里，正式计时使用普通 Release 二进制。

若暂无 Rust 实现，先录入原版 T、M，得到各自的目标预算 `T / 2` 和 `M × 0.70`。若目标不可达，报告具体路径、测量数据与差距，保留原始判定。只有在两端配置、数据集和质量证据齐全时，才能给出结论。
