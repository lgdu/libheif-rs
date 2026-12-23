# P5 交付报告 · HEIC 编码

> 历史结果沿用包含库内输出的总堆峰值。现行[验收口径](working-memory.zh-CN.md)在两端排除最终有效输出。本文数据未按新口径复测。

> 下文记录 P5 的历史行为和实测值。[P6 复测](p6.zh-CN.md)已修正 x265 build 199 及以上的小图差异。x265 2.5 的发布记录说明最大编码单元可按实例设置，P5 对进程级约束的判断依据是旧版头文件注释。

**四组同配置合成输入各测两次，八次都满足库自身提速至少 2 倍、堆峰值下降至少 30% 的目标。** 相比 libheif v1.23.7，Rust 核心提速 3.99～8.43 倍，堆峰值下降 66.67%～66.84%。八次对照的完整 HEIC 都逐字节相同，画质和体积差值为零。宽或高不足 64 的小图另有差异，见[小图对照](#小图对照)。真实照片尚未验收。

## 同机性能

| 合成图 | 测试 | 原版 ms | Rust ms | 提速 | 原版堆 MiB | Rust 堆 MiB | 峰值降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1080p 渐变与棋盘格 | 首测 | 9.937 | 1.976 | 5.028× | 9.890 | 3.294 | 66.69% |
| 1080p 渐变与棋盘格 | 复测 | 9.023 | 2.264 | 3.985× | 9.890 | 3.294 | 66.69% |
| 1080p 随机噪声 | 首测 | 25.793 | 3.060 | 8.428× | 16.386 | 5.459 | 66.68% |
| 1080p 随机噪声 | 复测 | 19.876 | 3.061 | 6.494× | 16.386 | 5.459 | 66.68% |
| 4K 渐变与棋盘格 | 首测 | 42.398 | 8.841 | 4.795× | 38.219 | 12.737 | 66.67% |
| 4K 渐变与棋盘格 | 复测 | 41.019 | 8.808 | 4.657× | 38.219 | 12.737 | 66.67% |
| 1921 × 1081 奇数尺寸 | 首测 | 10.633 | 2.191 | 4.852× | 9.942 | 3.297 | 66.84% |
| 1921 × 1081 奇数尺寸 | 复测 | 9.549 | 2.109 | 4.527× | 9.942 | 3.297 | 66.84% |

两次测试都在逻辑 CPU 1 上逐组串行执行。每行各预热 2 轮、正式测量 7 轮，逐轮交换原版和 Rust 的执行顺序。计时与堆统计分进程进行，共 56 组正式配对、224 次正式进程执行。耗时取各端 7 轮中位数，堆峰值取各端最大值，逐行按未舍入值判定。Rust 每次正式测量都只分配两块堆内存，峰值等于补边后的 I420 加完整 HEIC 文件。

按[多图验收口径](benchmarks.zh-CN.md)汇总四张图的耗时中位数，首测从 88.761 ms 降至 16.070 ms（5.52 倍），复测从 79.467 ms 降至 16.242 ms（4.89 倍）。两次跨图最大堆峰值都从 38.219 MiB 降至 12.737 MiB，下降 66.67%。

**波动**　1080p 随机噪声复测中，Rust 的单轮最高耗时与中位数之比最大。该组原版每轮耗时为 16.384～42.368 ms，Rust 为 2.831～7.599 ms。所有轮次均保留。中位数达标不能保证每轮耗时或尾延迟，其他平台和真实输入需另测。

## 文件大小与重建质量

| 合成图 | 原版完整文件 B | Rust 完整文件 B | 两端 RGB PSNR dB | 两端 RGB SSIM |
| --- | ---: | ---: | ---: | ---: |
| 1080p 渐变与棋盘格 | 343,524 | 343,524 | 52.329 | 0.995160 |
| 1080p 随机噪声 | 2,614,090 | 2,614,090 | 13.110 | 0.620797 |
| 4K 渐变与棋盘格 | 914,040 | 914,040 | 52.614 | 0.996888 |
| 1921 × 1081 奇数尺寸 | 337,827 | 337,827 | 52.370 | 0.995300 |

两次测量得到相同的文件大小和画质指标。文件一致表明 Rust 版在这些设置下没有引入额外损失。RGB 转 4:2:0 会对色度下采样，随后进行有损 HEVC 编码。固定种子 42 的 RGB 随机噪声相邻像素差异很大，重建质量明显低于渐变图。它用于测试难压缩内容，无法代表自然照片。

正式测量结束后，另用仅启用 `encode` 的 Release [命令行示例](../crates/heif-heic/examples/encode-heic.rs)编码同样四张图。输出与未插桩原版逐字节相同。用 Rust 解析容器并经 libde265 解码后，NCLX、可见 I420 和 RGB8 均与原版一致。

[HEIC 质量参数回归测试](../benchmarks/libheif/test_benchmark.py)核对 64 × 64 和 129 × 97 两种尺寸，分别设置质量 0、1、50、79、80、81、99、100。共 16 对完整文件均逐字节相同。这组测试只检查输出，不计入性能统计。

## 小图对照

[上游 x265 插件](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/plugins/encoder_x265.cc#L815-L863)在原始宽或高不足 64 时将编码树单元（CTU）缩到 32 或 16。x265 要求进程内的编码器使用一致的最大编码单元大小。Rust 为支持同进程混合尺寸调用，固定使用 64，并通过补边和裁剪保留可见尺寸。若同进程另有 x265 用户，需要协调该设置。

[小图检查](../benchmarks/libheif/check_small_heic.py)单独用质量 80、单线程的渐变与棋盘格输入回读。四张图都恢复了正确的显示尺寸，两个解码器对每份文件的可见 I420 结果一致。原版与 Rust 的四对文件均有字节差异，即使大小相同也有可能如此。由于编码参数不同，这四组不参与上表的性能验收。

| 可见尺寸 | 原版 → Rust 字节数 | 原版 → Rust PSNR dB | 原版 → Rust SSIM |
| --- | ---: | ---: | ---: |
| 1 × 1 | 434 → 424 | 52.902 → 52.902 | 0.955570 → 0.955570 |
| 32 × 32 | 660 → 662 | 38.372 → 38.349 | 0.950829 → 0.950296 |
| 49 × 98 | 1,461 → 1,458 | 44.085 → 44.070 | 0.983032 → 0.982988 |
| 63 × 64 | 1,113 → 1,113 | 44.021 → 44.028 | 0.979656 → 0.979787 |

## 测量和核对方法

[测量代码 b9a45f3](https://github.com/lgdu/libheif-rs/commit/b9a45f37f36d0ae552103d97f76369f345fb4386) 在 Linux x86-64、AMD EPYC 9V74 上运行，GCC 14.2.0、rustc 1.100.1，Release 构建，Rust 像素转换使用 AVX2。两端均使用 x265 4.1+1-1d117be、Main Still Picture、medium、SSIM 调优、质量 80（CRF 10），单帧线程且禁用线程池。[上游插件](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/plugins/encoder_x265.cc#L247-L266)默认预设为 `slow`。本项目一直在基准程序中显式选择 `medium`，Rust 目前也固定为 `medium`，还没有预设选择接口。输入为紧密排列的 RGB8，编码为 8 位 4:2:0，全范围 NCLX 1/13/6。

- **计时**从收到内存 RGB8 起，到编码器刷新完成、内存中的 HEIC 文件就绪。逐次扣除原生 x265 API 调用和调用方填充、接收数据的时间。保留库内分配、像素转换、补边、接口适配、码流处理和封装。原版在 `heif_context_write` 返回后停表，调用方随后释放的对象不计时。Rust 在 `encode` 返回后停表，内部临时平面的释放已计时。文件读写、素材准备、回读和画质计算均在计时区外。实际编码还需花费 x265 的时间，不能据此推断端到端提速。
- **堆峰值**取库直接申请且同时存活的最大字节数，1 MiB = 1,048,576 字节。原版计入库内图像平面、临时缓冲区和码流等。两端都排除 x265 工作区、调用方输入与接收区、栈和分配器开销。此指标不能用来推算整进程 RSS。
- **完整文件**在正式计时前核对。原版和 Rust 的计时、堆统计版本分别与未插桩原版的完整 HEIC 逐字节比较。任何差异都会中止配对基准。正式测量进程只检查输出字节数，避免重复导出文件。两端各自的文件用 libheif 1.23.7 和 libde265 1.0.15 回读，检查显示尺寸、NCLX 和 I420。另用 FFmpeg 7.1.5 的原生 HEVC 解码器解码 libheif 提取的参数集和图像数据，逐字节比对可见 I420 像素。第二条路径独立验证 HEVC 解码，两者共用 libheif 解封装。
- **[画质](../benchmarks/libheif/fidelity.py)**使用同一 libheif/libde265 解码器的 RGB8 重建图，各自与编码前输入比较。PSNR 使用三个颜色通道的均方误差和峰值 255。SSIM 按通道计算互不重叠的 8 × 8 窗口，使用总体方差与协方差，K₁ = 0.01、K₂ = 0.03。边缘窗口按有效面积加权，最后平均三通道。

## 实现与边界

[像素转换](../crates/heif-pixels/src/i420.rs)直接借用输入，在一个 I420 缓冲区中转换并复制边缘像素。每边向上取偶数且至少为 64。[x265 适配层](../crates/heif-heic/src/x265.c)借用这三个平面。Rust 在原生 NAL 仍有效时[校验 SPS、提取配置](../crates/heif-heic/src/encoder/mux.rs)，用[通用单图写入器](../crates/heif-core/src/single.rs)预分配最终文件。VPS、SPS、PPS 写进 `hvcC`，图像数据写入 `hvc1` 对应的 `mdat`。`ispe` 记录补边尺寸，必要时使用 `clap` 指定可见区域。

启用 `heif-heic` 的 `encode` 特性后，使用 `heif_heic::encode(rgb, width, height, quality)` 或 `encode_with_threads`。质量为 0～100，按 `(100 - quality) / 2` 映射到 CRF，100 也不保证 RGB 无损。线程预算为 1～64，默认 1。每边允许 1～65,535 像素，补边后像素不得超过 142,606,336，实际能力还受后端限制。部分受限容器在多线程时会报告 x265 的 NUMA 绑核警告，本次单线程对照没有警告。暂不支持透明通道、高位深、HDR、无损模式、动画、图块或保留 EXIF 和 ICC。分发启用 x265 的二进制前请核对 [x265 的 GPL 或商业授权](https://www.videolan.org/developers/x265.html)和适用的 HEVC 专利要求。

## 复现

按[基准指南](benchmarks.zh-CN.md)安装原版依赖和 Rust 1.85 或更新版本。在仓库根目录运行以下命令，按本机允许的 CPU 集合修改 `taskset` 的编号。

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
benchmarks/libheif/build.sh
cargo build --release --locked -p heif-heic --features bench,encode --example heic-encode-worker

for trial in 1 2; do
  for sample in 1920x1080-gradient 1920x1080-noise 3840x2160-gradient 1921x1081-gradient; do
    taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --case heic-encode \
      --synthetic "${sample%-*}" --pattern "${sample##*-}" --quality 80 --threads 1 \
      --warmup 2 --runs 7 --output "bench-results/heic-encode-$sample-$trial.json" || exit 1
  done
done

python3 benchmarks/libheif/check_small_heic.py
```

### 本地真实素材

任选一个目录，保持宽高均至少为 64。`--rgb-dir` 读取 RGB 模式的 PNG、JPEG 或 PPM。`--corpus` 把 HEIC、HEIF、HIF 或 AVIF 主图预解码一次，以所得 RGB8 为两端共同输入和画质参照。请按[素材指南](corpus.zh-CN.md)将素材和报告保存在本地。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /your/local/rgb
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --corpus /your/local/heif
```

查看 JSON 的 `comparison.heic-encode` 和两端的逐图 `reconstruction`。多图时汇总各图耗时中位数之和，取跨图的堆峰值最大值。性能未达标也会保留测量结果。
