# P1 与 P2 交付报告 · AVIF 解码

> 历史结果沿用包含库内输出的总堆峰值。现行[验收口径](working-memory.zh-CN.md)在两端排除最终有效输出。本文数据未按新口径复测。

> 本文记录 P2 时的 8 位 4:2:0 基线。[P6 解码报告](p6.zh-CN.md)另列 10 位 4:2:0 和 8 位 4:4:4、原生平面输出和回归结果。[第二批](p6-depth.zh-CN.md)增加 10 位 4:4:4 与尾延迟实测。 单色、4:2:2 以及原生平面性能见 [P6 第三批](p6-planes.zh-CN.md)。

**在本机四张合成图的两次独立对照中，AVIF 解码均通过两项核心目标。** 耗时按每次测试的中位数比较，提速 3.38～5.22 倍。库自身的峰值存活堆内存下降 33.48%～60.11%。正式验收还需相同机器上的真实照片与保留集。HEIC 解码、两项编码和整个进程的性能没有包含在结论中。

## 同机对照

[测量代码 9962a65](https://github.com/lgdu/libheif-rs/commit/9962a6554ecf643e74a8b43dec5d12f2785dae7d)，Linux x86-64，AMD EPYC 9V74，绑定逻辑 CPU 1。原版为 libheif v1.23.7，GCC 14.2 Release，Rust 为 rustc 1.100.1 Release，两端动态链接相同的 dav1d 1.5.1，线程参数 1。Rust 运行时检测到 AVX2。每行独立预热 2 轮、正式测量 7 轮。两端共 56 组配对、224 次正式进程执行。每一组都从相同的内存文件解码到完整 RGB8 输出。

| 合成图 | 测试 | 原版 ms | Rust ms | 提速 | 原版堆 MiB | Rust 堆 MiB | 峰值降幅 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1080p 渐变与棋盘格 | 首测 | 7.281 | 2.011 | 3.621× | 8.927 | 5.933 | 33.54% |
| 1080p 渐变与棋盘格 | 复测 | 7.445 | 2.011 | 3.703× | 8.927 | 5.933 | 33.54% |
| 1080p 噪声 | 首测 | 10.197 | 2.212 | 4.611× | 10.572 | 5.933 | 43.89% |
| 1080p 噪声 | 复测 | 9.402 | 1.998 | 4.705× | 10.572 | 5.933 | 43.89% |
| 4K 渐变与棋盘格 | 首测 | 34.538 | 9.739 | 3.546× | 35.676 | 23.730 | 33.48% |
| 4K 渐变与棋盘格 | 复测 | 30.393 | 8.994 | 3.379× | 35.676 | 23.730 | 33.48% |
| 1080p 有限范围 BT.709 | 首测 | 15.012 | 2.896 | 5.183× | 14.871 | 5.933 | 60.11% |
| 1080p 有限范围 BT.709 | 复测 | 14.845 | 2.842 | 5.224× | 14.871 | 5.933 | 60.11% |

每次均要求耗时中位数不超过同轮原版的 50%，堆峰值最大值不超过原版的 70%。比值由未舍入数据计算。首测 4K 中原版及 Rust 各有单轮达到 88.837 ms 和 39.975 ms，噪声图 Rust 有一轮达到 18.997 ms。所有轮次均保留。结论只适用于上述中位数与堆峰值，不能用于推断最慢请求的延迟。

## 实现与测量边界

- **P1 容器解析。** [heif-core](../crates/heif-core/src/item.rs) 通过 `Boxes` 和 `PrimaryItem` 定位主图、关联属性、辅助关系及数据区间。支持普通和扩展长度、文件内 `mdat` 与 `idat`。连续区间借用输入，分散区间按顺序拼接。限制 1,000 个项目、每项目 32 个数据区间、100 个属性和 256 MiB 的主图码流。拒绝外部引用、范围越界和不支持的必要属性。
- **P2 解码。** [heif-avif](../crates/heif-avif/src/lib.rs) 调用 dav1d 解压 AV1。薄 C 接口将版本相关结构放在栈上，借用输入，保持解码帧有效直到 Rust 写完 RGB8，随后释放帧并关闭解码器。Rust 直接读取三平面有效行，合并最近邻色度上采样、颜色转换和 RGB 写出。全范围使用定点计算，有限范围保留浮点运算顺序。x86-64 上按 CPU 能力选择 AVX2，行尾和其他平台使用标量实现。
- **输出校验。** 每个文件先与未插桩原版逐字节比较 RGB8、I420 有效像素及 NCLX 的原色、传递特性、矩阵和范围。仅核对原始平面时启用 `output_image_nclx_profile_passthrough`，防止默认输出配置把有限范围的 YUV 再转成全范围。计时仍请求标准 RGB8。有限范围数据的首版标量实测仅 1.26 倍，增加向量化后重新测了全部四组。
- **耗时。** [运行器](../benchmarks/libheif/run.py) 交替两端顺序。每轮计算完整操作耗时扣除原生 API 和外部调用方时间，保留解析、适配、复制、转换、分配和计时开销。磁盘读写与独立校验不计入。未通过对照时不输出性能报告。
- **内存。** 在独立进程跟踪直接申请且同时存活的堆字节。Rust 使用隔离进程的全局分配器，原版使用单独链接的分配计数器。四个样本中 Rust 在每次正式解码只分配一个 RGB8 输出，正好是宽 × 高 × 3 字节。分段数据、额外的 AV1 配置数据可能需要临时缓冲区。dav1d 内部帧、调用方输入、栈及分配器额外开销均排除。借用原生帧会延长帧的持有时间，整进程 RSS 的降幅需要另测。

## 支持范围

本次覆盖不透明、8 位、4:2:0、单幅 `av01` 静态主图。支持颜色矩阵编号 1、2、4、5、6、7、9 和两种范围。限制单图 142,606,336 像素，核对解码尺寸与 `ispe`。缺少 AVX2 的平台可使用标量实现，性能目标只在本机验证。首版尚未支持 10 位、透明或其他辅助图、图块合成、裁剪、旋转、镜像、动画、ICC 显示色彩管理及通用 C ABI。

## 在本地复现

按[基准指南](benchmarks.zh-CN.md)安装系统依赖，准备 Rust 1.85 或更新版本。从仓库根目录执行。将示例 CPU 编号替换为机器允许使用的逻辑 CPU。首测和复测各执行一次相同命令。

```sh
benchmarks/libheif/build.sh
cargo build --release --locked -p heif-avif --features bench --example avif-worker

taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --synthetic 1920x1080
taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --synthetic 1920x1080 --pattern noise
taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --synthetic 3840x2160
```

前三张合成图用原版 libheif 和 libaom 3.12.1 编成 AVIF，质量 80、speed 6。噪声种子为 42。第四张由 FFmpeg 7.1.5 单独生成，使用 BT.709 矩阵和有限范围，CRF 28。报告里 `input=corpus` 对应这张生成的图片，编码参数以此命令为准。

```sh
mkdir -p target/p2-limited
ffmpeg -loglevel error -f lavfi -i testsrc2=size=1920x1080:rate=1 -frames:v 1 \
  -pix_fmt yuv420p -c:v libaom-av1 -cpu-used 6 -threads 1 -crf 28 -still-picture 1 \
  -color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709 target/p2-limited/test.avif
taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --corpus target/p2-limited
```

### 本地真实素材

单独建立仅包含受支持 AVIF 的目录。命令不上传文件。按[素材指南](corpus.zh-CN.md)保留原图和报告。

```sh
taskset -c 1 python3 benchmarks/libheif/run.py --compare-rust --corpus /your/local/avif
```

多个样本按每张图的耗时中位数之和与所有正式轮次的堆峰值最大值判定。检查 `comparison.avif-decode.time_pass` 和 `heap_pass`。两项均满足时 `passed` 为真。
