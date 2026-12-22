# libheif v1.23.7 自身耗时与堆峰值

HEIC 和 AVIF 的编码、解码分别验收。每张表的原版列来自合成图实测，目标列按耗时减半、堆峰值降低 30% 算出。Rust 路径的同机对照见 [AVIF 解码](avif-decode.zh-CN.md)、[HEIC 解码](heic-decode.zh-CN.md)和 [AVIF 编码](avif-encode.zh-CN.md)。正式验收仍要使用同一套本地真实样本。

按[验收方法](benchmarks.zh-CN.md)计入容器、像素转换、元数据、适配器内的复制和包装。每轮从操作耗时中扣除原生 API 调用及调用方填充和接收数据的耗时。堆峰值只统计 libheif 直接申请且同时存活的堆内存，包括它创建的图像平面。原生库工作区、调用方缓冲区、栈和分配器开销均排除。整进程 RSS 仅供[历史诊断](codecs.zh-CN.md)使用。

[基准代码 6adaa6f](https://github.com/lgdu/libheif-rs/commit/6adaa6f5c93ce84e9f5388a3bac628c855256135)运行于 Linux x86-64、AMD EPYC 9V74，固定单个逻辑 CPU，GCC 14.2.0。使用 x265 4.1、libde265 1.0.15、libaom 3.12.1 和 dav1d 1.5.1。输入和输出统一为 RGB8 与完整文件，压缩图像采用 8 位 4:2:0，质量参数 80，线程参数 1，x265 medium、libaom speed 6。

每行对应一张图和一项操作。计时和内存分别在独立进程执行，预热 2 轮，正式测量 7 轮，按耗时中位数和堆峰值最大值统计。两种测量版本均先与原版逐字节核对输出。每列独立舍入，实际判定使用原始值，内存目标按整字节向下取整。

## 1920 × 1080 渐变与棋盘格

| 方向 | 原版耗时 ms | 目标上限 ms | 原版堆峰值 MiB | 目标上限 MiB |
| --- | ---: | ---: | ---: | ---: |
| HEIC 编码 | 9.493 | 4.746 | 9.890 | 6.923 |
| HEIC 解码 | 8.002 | 4.001 | 9.235 | 6.464 |
| AVIF 编码 | 8.355 | 4.178 | 8.965 | 6.276 |
| AVIF 解码 | 7.443 | 3.721 | 8.927 | 6.249 |

## 1920 × 1080 随机噪声，种子 42

| 方向 | 原版耗时 ms | 目标上限 ms | 原版堆峰值 MiB | 目标上限 MiB |
| --- | ---: | ---: | ---: | ---: |
| HEIC 编码 | 19.580 | 9.790 | 16.386 | 11.470 |
| HEIC 解码 | 8.590 | 4.295 | 11.400 | 7.980 |
| AVIF 编码 | 13.000 | 6.500 | 13.902 | 9.732 |
| AVIF 解码 | 9.988 | 4.994 | 10.572 | 7.401 |

## 3840 × 2160 渐变与棋盘格

| 方向 | 原版耗时 ms | 目标上限 ms | 原版堆峰值 MiB | 目标上限 MiB |
| --- | ---: | ---: | ---: | ---: |
| HEIC 解码 | 31.470 | 15.735 | 36.476 | 25.533 |
| AVIF 解码 | 31.799 | 15.899 | 35.676 | 24.973 |

## 哪些优化值得先试

- **解码先验证能否去掉一个完整的 I420 副本。** 1080p 的紧密 RGB8 输出需要 5.933 MiB。AVIF 解码目标只给其余缓冲区留下约 0.316 MiB。一份紧密 I420 占 2.966 MiB，超过所需削减的 2.678 MiB。若它与输出同时处于峰值，直接借用 dav1d 的像素平面并逐行写入 RGB8 有机会达标。还要测实际生命周期、行距填充和其他副本。
- **编码按内容分开验证。** 同尺寸 HEIC 编码的堆峰值从渐变图的 9.890 MiB 增至噪声图的 16.386 MiB。应分别测量输入平面、压缩包复制和容器扩容，先验证借用输入与分段写入。
- **时间目标需要分段验证。** 在相同后端下，先拆分像素转换、复制与容器处理，再比较标量和 SIMD 实现。1080p 渐变图的 AVIF 编码有一轮达 24.83 ms，7 轮中位数为 8.355 ms。保留全部轮次，正式比较需在同机交替复测。内存节省量不能直接推导提速幅度。

## 如何复测

先按[构建说明](benchmarks.zh-CN.md)安装依赖。示例使用逻辑 CPU 1，请按本机允许的 CPU 集合调整。真实素材仅在本机运行，默认报告留在 `bench-results/`。

```sh
benchmarks/libheif/build.sh
taskset -c 1 python3 benchmarks/libheif/run.py --core-only --synthetic 1920x1080
taskset -c 1 python3 benchmarks/libheif/run.py --core-only --synthetic 1920x1080 --pattern noise
taskset -c 1 python3 benchmarks/libheif/run.py --core-only --synthetic 3840x2160 \
  --case heic-decode --case avif-decode

# 本地目录同时包含 HEIC 和 AVIF
python3 benchmarks/libheif/run.py --core-only --corpus /your/local/corpus
```
