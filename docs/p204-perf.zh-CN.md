# P20.4　固定 dav1d 的 AVIF 解码验收

[逐图结果](p20/perf/decode.csv) · [库自身计时](p20/perf/self-trials.csv) · [整图计时和 RSS](p20/perf/trials.csv) · [构建摘要](p20/perf/builds.csv)

**24/24 组同时满足 libheif 自身至少加速 2 倍和整进程峰值内存至少下降 30%。** 库自身加速 2.88–6.80 倍，峰值下降 31.88%–58.34%。整体解码实际加速 1.13–1.93 倍，单独记录。原版 libheif 1.23.7 和 [Rust c209be3](https://github.com/lgdu/libheif-rs/tree/c209be3ba6461f1efb997b89726829b174e2d77c) 在每台机器上加载同一份 dav1d 1.0.0。没有修改解码器。两台 ARM64 机器的 dav1d 二进制摘要也相同。

[上轮记录](https://github.com/lgdu/libheif-rs/blob/3676348949acbec31b5e15f202bf79902ab76ef0/docs/p204-perf.zh-CN.md)保留原始计时和基线。两次测量的 24 组都通过。

## 四份图像逐一验收

表中每格为四份文件的最小和最大值。所有比率使用未舍入的数值判定。x86-64 和第一台 ARM64 由 [GitHub 托管](https://github.com/lgdu/libheif-rs/actions/runs/52600824647)，另在自持 ARM64 复核。

| Linux | 逻辑 CPU | libheif 自身加速 | 整体峰值 RSS 降幅 | 整体解码加速 | 同时达标 |
|---|---:|---:|---:|---:|---:|
| 托管 x86-64 | 1 | 3.66–6.59× | 34.96%–44.43% | 1.26–1.60× | 4/4 |
| 托管 x86-64 | 2 | 2.88–6.80× | 31.88%–56.00% | 1.40–1.93× | 4/4 |
| 托管 ARM64 | 1 | 2.98–3.96× | 36.56%–47.59% | 1.13–1.32× | 4/4 |
| 托管 ARM64 | 2 | 3.05–3.97× | 32.29%–58.34% | 1.19–1.60× | 4/4 |
| 自持 ARM64 | 1 | 3.90–5.27× | 36.76%–47.91% | 1.17–1.43× | 4/4 |
| 自持 ARM64 | 2 | 3.53–5.37× | 32.21%–58.04% | 1.30–1.81× | 4/4 |

[四份公开文件](../benchmarks/heic-public/holdout.py)沿用 P19 的不透明静图集。`pitm` 是 4096×800 四块网格，`cosmos` 是 2048×858 全范围 4:4:4，`fox-8` 和 `fox-10` 是 1204×800 的 8 位和 10 位有限范围 4:2:0。所有 RGB8 输出和 P19 的 SHA-256 逐一一致。这里的 24 组来自重复测试这四张图。357 份公开文件另作功能回归，不能用这张表推断全部静图、透明图、动画或 HDR 的性能。

最接近峰值门槛的是 x86-64 双 CPU 的 `pitm`，从 22,672 KiB 下降到 15,444 KiB。托管机器有波动，保留了每次的 KiB 数和按最大值计算的方法。

## 两组计时相互独立

- **整图与内存。** 从解析已驻留的文件开始，到完整 RGB8 主图可用为止。程序各预热两轮，再各运行 12 个独立进程。原版、[前版 2ffd7bd](https://github.com/lgdu/libheif-rs/tree/2ffd7bd254170891ae62cdb0e3b2344f2e2a5cb9)和当前版的六种顺序各用两次。耗时取中位数，整进程峰值 RSS 取 12 次最大值，保留解码器、文件和全部输出所用内存。只要当前峰值不超过原版的 70% 即通过内存项。
- **libheif 自身。** 使用相同的对象文件另行[链接](../benchmarks/heic-public/avif_meter.py)两端的[计时程序](../benchmarks/heic-public/avif_meter.c)，核对 8 个原版、10 个 Rust 端实际调用的 dav1d 符号。按 AB、BA 交替，各预热两次、测 12 次。每次先在本进程扣除解码器时间，分别取两端剩余时间的中位数，相除得到加速倍数。由库传入的分配与释放回调计回库自身。计时调用本身有小量开销，整图和 RSS 使用无插桩程序。
- **重叠处理。** 单 CPU 和非网格的主计时为总墙钟时间减去 dav1d 调用区间的并集。双 CPU 网格的两个工作线程可一边转换、一边解码别的图块，四个 dav1d 上下文各用单线程。此时用进程 CPU 时间减去各线程在 dav1d 内的 CPU 时间之和，保留并行的库工作。表内 `self_clock` 标出这一项。另列 `solo_speedup` 和 `cpu_speedup`，前者只统计未被任何原生调用覆盖的墙钟区间，后者按网格进程或非网格调用线程核算 CPU。按这两种口径分别复核也都超过 2 倍。
- **判定。** 仅 `self_ok` 和 `memory_ok` 决定 `both_ok`。`overall_speedup` 为不插桩的整体解码耗时比。P19 及更早的报告保留当时的整图门槛和工作堆口径。

## 实际收益来自哪里

Rust 的 AVX2 和 NEON 让相邻两行复用有限范围 4:2:0 的色度计算，奇数宽高、行尾和其他色度格式继续走对应的安全路径。Linux ARM64 在大输出首次写入时提前准备页。`write_avif_rgb8` 可复用调用方的缓冲区，正式计分仍每次新建输出。

对比已优化过的 P20.3，自持 ARM64 的 `fox-8` 像素阶段加速 1.38–1.39 倍，`fox-10` 加速 1.20 倍。24 组相对 P20.3 的整图比为 0.997–1.061 倍，有少数轻微回退。单 CPU 分段中，dav1d 占 Rust 解码总耗时约 83%–96%，直接限制整图可获得的收益。

[分段](p20/perf/stages.csv)、[输出重放](p20/perf/output.csv)和 [Rust 分配](p20/perf/allocations.csv)分开采集，[诊断汇总](p20/perf/analysis.csv)列出首次写入、逐页预触和已驻留缓冲区的差异。非网格 RGB8 在 Rust 堆上只分配一次输出。网格临时空间单 CPU 约 1.38 MiB，双 CPU 最多约 2.75 MiB。该分配统计只用于诊断。

## 复测

在三个干净的 Linux 环境使用 Rust 1.85.0 和相同的两个工作树。[托管流程](../.github/workflows/p20-avif.yml)给出了编译环境和固定的前版。两个 ARM64 结果分别由独立机器采集。可用下列命令复核公开的原始记录或由三份新报告重新汇总。

```sh
python3 -m unittest discover -s benchmarks/heic-public -p 'test_p204_report.py' -v
bash benchmarks/heic-public/p204.sh ../previous "$(mktemp -d)"
python3 benchmarks/heic-public/p204_report.py hosted-x86.json hosted-arm.json self-arm.json \
  --output target/p204/report
```
