# P4 交付报告 · AVIF 编码

> 历史结果沿用包含库内输出的总堆峰值。现行[验收口径](working-memory.zh-CN.md)在两端排除最终有效输出。本文数据未按新口径复测。

**四张合成图各做两次同机对照，八次均通过时间和内存目标。** 相比 libheif v1.23.7，Rust 版的库自身耗时中位数提速 3.79～7.20 倍，库自身的堆峰值降低 66.67%～66.85%。在相同的 libaom 和编码设置下，原版与 Rust 输出的完整 AVIF 逐字节相同，文件大小、PSNR 和 SSIM 差值均为零。

## 同机测试

[测量代码 1c5a0af](https://github.com/lgdu/libheif-rs/commit/1c5a0af2ac1ffce88defcd5a6ae81aafd2a59e1c)，Linux x86-64，AMD EPYC 9V74，GCC 14.2.0 与 rustc 1.100.1 的 Release 构建，Rust 使用 AVX2。两端动态链接同一份 libaom 3.12.1，静态单图编码（All-Intra），8 位 4:2:0，全范围 NCLX 1/13/6，质量 80，speed 6，SSIM 调优，单线程。

| 合成图 | 测试 | 原版 ms | Rust ms | 提速 | 原版堆 MiB | Rust 堆 MiB | 峰值降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1080p 渐变与棋盘格 | 首测 | 10.002 | 1.796 | 5.568× | 8.965 | 2.986 | 66.70% |
| 1080p 渐变与棋盘格 | 复测 | 9.170 | 2.347 | 3.908× | 8.965 | 2.986 | 66.70% |
| 1080p 随机噪声 | 首测 | 14.444 | 2.007 | 7.195× | 13.902 | 4.632 | 66.69% |
| 1080p 随机噪声 | 复测 | 14.447 | 2.132 | 6.776× | 13.902 | 4.632 | 66.69% |
| 4K 渐变与棋盘格 | 首测 | 36.152 | 9.550 | 3.786× | 35.820 | 11.938 | 66.67% |
| 4K 渐变与棋盘格 | 复测 | 41.024 | 8.884 | 4.618× | 35.820 | 11.938 | 66.67% |
| 1921 × 1081 奇数尺寸 | 首测 | 10.823 | 1.866 | 5.801× | 9.034 | 2.995 | 66.85% |
| 1921 × 1081 奇数尺寸 | 复测 | 10.920 | 2.189 | 4.988× | 9.034 | 2.995 | 66.85% |

两端逐轮交换运行顺序。每行独立预热 2 轮，正式测量 7 轮，计时与堆统计用不同的新进程，共 56 组配对、224 次正式进程执行。核心耗时取各自 7 轮中位数，堆峰值取各自最大值。用原始值判定 Rust 耗时是否不超过原版的 50%、堆峰值是否不超过 70%。全部轮次保留，不能从中位数推断尾延迟。

每组两端固定在同一个逻辑 CPU。不同组在同机分核并行，1080p 渐变使用 CPU 1，1080p 噪声和 4K 依次使用 CPU 2，奇数尺寸使用 CPU 3。共享缓存、内存带宽和主机调度可能引入波动。不同机器、真实照片与无 AVX2 平台需要单独验证。

4K 首测中，原版和 Rust 的单轮最高值分别为 44.757 ms 和 54.070 ms。常规复测时分别为 63.870 ms 和 12.092 ms。全部常规测试结束后在相同 CPU 2 上单独加测 4K，原版与 Rust 的中位数为 37.794 ms 和 8.395 ms，提速 4.502 倍，堆峰值下降 66.67%。这次原版的单轮范围为 36.135～244.695 ms，Rust 为 8.141～46.448 ms。加测单列，不计入表中八次对照的范围。样本量不足以判断尖峰成因或长期出现频率。

## 文件大小与重建质量

每次验证都比较包含容器的完整文件。渐变与棋盘格由基准程序的 `gradient` 模式生成，奇数尺寸组使用同一图案。原版与 Rust 的计时和堆统计程序分别输出 AVIF，与未插桩原版逐字节核对。原版和 Rust 各自的文件都用 libheif 1.23.7 搭配 dav1d 1.5.1，以及 FFmpeg 7.1.5 搭配 libaom-av1 解码，核对实际尺寸、8 位 I420 有效像素和原版读取的颜色信息。画质指标使用同一参考解码器 libheif/dav1d，将两份 RGB8 重建图分别与编码前的 RGB8 输入比较。

| 合成图 | 原版完整文件 B | Rust 完整文件 B | 两端 RGB PSNR dB | 两端 RGB SSIM |
| --- | ---: | ---: | ---: | ---: |
| 1080p 渐变与棋盘格 | 20,443 | 20,443 | 49.851 | 0.994272 |
| 1080p 随机噪声 | 1,746,135 | 1,746,135 | 13.097 | 0.620052 |
| 4K 渐变与棋盘格 | 75,805 | 75,805 | 50.139 | 0.995401 |
| 1921 × 1081 奇数尺寸 | 20,851 | 20,851 | 49.923 | 0.994375 |

相同的文件只能说明 Rust 路径没有带来额外损失。RGB 到 4:2:0 的色度下采样和有损 AV1 仍会改变像素。随机噪声由种子 42 生成，相邻像素的色度差异很大，2 × 2 块平均会丢失大量细节。它用于测试难压缩内容，无法代表自然照片。

[质量计算](../benchmarks/libheif/fidelity.py)将 RGB 三个通道全部纳入均方误差，PSNR 以 255 为峰值。SSIM 在每个通道上按互不重叠的 8 × 8 窗口计算，使用总体方差、总体协方差、K₁ = 0.01、K₂ = 0.03，按有效面积加权，再对三通道取平均。边缘窗口只使用有效像素。此口径与高斯加权或只看亮度的 SSIM 不可直接对比。

## 性能收益与统计边界

- [RGB8 转 I420](../crates/heif-pixels/src/i420.rs) 直接借用调用方输入。保持原版的 RGB 整数平均、浮点矩阵运算顺序和舍入规则。AVX2 每次读取两行各 16 个像素，行尾使用标量路径，奇数边长按剩余有效样本平均。
- [libaom 适配](../crates/heif-avif/src/aom.c) 用 `aom_img_wrap` 引用 Rust 的 I420 平面，在 C 栈上管理版本相关结构。Rust 在原生数据包有效期间[写入完整容器](../crates/heif-avif/src/encoder/mux.rs)，按序列头确定 `av1C` 的级别，一次性分配结果并写入码流。编码器刷新和检查也包含在操作内。
- 计时从收到内存 RGB8 开始，到完整 AVIF 就绪结束，扣除原生 API 调用与调用方填充、接收缓冲区的时间。保留库自身的转换、分配、接口适配、码流复制和封装。样本准备、文件读写、画质计算和回读校验在计时之外。指标不反映包括 libaom 在内的完整编码墙钟时间。
- 库直接申请且同时存活的堆字节计入峰值。每次 Rust 正式测量都有两次分配，包括宽高向上取偶数后的 I420 平面和完整 AVIF 输出。原版计入其内部输入平面、临时图像与码流等分配。原生库内部工作区、调用方原图与接收区、栈和分配器开销均排除。该指标不能推断整进程 RSS。

## 支持范围和复现

启用 `heif-avif` 的 `encode` 特性后，使用 `heif_avif::encode(rgb, width, height, quality)` 或 `encode_with_threads`。输入为紧密排列的 RGB8，输出为单幅、不透明、8 位 4:2:0 AVIF。默认 1 线程，可选 1～64，质量参数 0～100。单边最大 65,535 像素，总像素数上限为 142,606,336，实际还受后端限制。暂不涵盖无损 RGB、透明通道、10 位、HDR、动画、图块和 EXIF 或 ICC 的保留。

按[基准指南](benchmarks.zh-CN.md)安装系统依赖与 Rust 1.85 或更高版本。使用与构建环境匹配的 Python。以下脚本从项目根目录执行，默认在允许使用的单个逻辑 CPU 上依次运行。修改 CPU 编号以适配本机。

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
benchmarks/libheif/build.sh
cargo build --release --locked -p heif-avif --features bench,encode --example avif-encode-worker

for trial in 1 2; do
  for sample in 1920x1080-gradient 1920x1080-noise 3840x2160-gradient 1921x1081-gradient; do
    taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --case avif-encode \
      --synthetic "${sample%-*}" --pattern "${sample##*-}" --quality 80 --threads 1 \
      --warmup 2 --runs 7 --output "bench-results/avif-encode-$sample-$trial.json" || exit 1
  done
done
```

单独加测用相同参数和逻辑 CPU 2，确保没有其他基准同时运行。

```sh
taskset -c 2 python3 benchmarks/libheif/run.py --compare-rust --case avif-encode \
  --synthetic 3840x2160 --pattern gradient --quality 80 --threads 1 --warmup 2 --runs 7
```

### 本地真实素材

用以下任一命令。第一条将 RGB 模式的 PNG、JPEG、PPM 转为紧密排列的 RGB8。第二条对 HEIC、HEIF、HIF 或 AVIF 预解码一次，画质参照对象是预解码后的 RGB8。两条命令均只在本地处理素材，保管方式见[素材指南](corpus.zh-CN.md)。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgb-dir /your/local/rgb
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --corpus /your/local/heif
```

查看 JSON 里的 `comparison.avif-encode` 和每张图的 `reconstruction`。多图使用逐图耗时中位数之和以及跨图的堆峰值最大值。输出不一致会中止比较。性能未达标会保留原始测量记录。
