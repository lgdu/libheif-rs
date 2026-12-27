# P13.10　序列、插件与传感器边界

> [P14.1 第二批](p141b.zh-CN.md)为静图重编码增加了 `libheif-rs:preserve-capture`。下表记录默认行为。开启选项后，Rust 还可读写 HEIC、AVIF 中的传感器表。

[本地 x86-64 结果](p1310-boundaries.csv)有 50 行。28 行来自同一 C11 程序切换 libheif 1.23.7 与 Rust 动态库的互读，22 行摘自工作区全特性测试日志。[双平台运行](https://github.com/lgdu/libheif-rs/actions/runs/52057834948)另验 28 条 C 端结果。两类结果分开计数，均不增加公开样本数或上游 Catch2 测试数。

## C 端互读

[客户端](../benchmarks/c-api/p1310.c)使用原版头文件编译。每次运行先核实实际加载的动态库。两个写端各自产生测试文件，再由两个读端分别重开，四组组合通过相同的字段和内容断言。[执行脚本](../benchmarks/c-api/p1310.py)还会比对每组的记录。

| 场景 | 记录数 | 结果 |
|---|---:|---|
| 变长元数据轨 | 4 | AVIF 单帧与 1,024 个 URI 元数据样本共存。每秒 1,536 个单位，该帧恰好 1 秒。逐个释放写入的样本，检查读回顺序、每一字节、交替的 1 和 2 个时间单位及结束码 13。释放轨道后仍可读取保留的第一个样本。 |
| 延迟解码插件 | 12 | v6 测试插件接收 AV1 压缩包。先返回 48 或 49 次空输出，第 49 或 50 次取到像素。连续 50 次为空则停止，返回 `7/0`，输出为空。三种情况均只调用一次排空和一次释放。 |
| HEIC 和 AVIF 传感器表 | 8 | 输入内存图像各有两张偏振表、一张坏点表及一张非均匀性校正表。两个编码器路径写出后，两端重读均取不到这些表。原版需要通过传感器专用接口读回时，请使用下述非压缩路径。 |
| 非压缩 `unci` 传感器表 | 4 | 原先 Rust 在封装和解码时丢失传感器表。补齐 `splz`、`sbpm`、`snuc` 后，两个写端的文件均在两端恢复全部四张表。 |

`unci` 用 64×64、8 位 RGB 分平面图像验证。红、绿、蓝的分量 ID 分别为 1、2、3。写入首张偏振表和校正表的 ID 为 `[3, 1, 3]`，读回均为 `[1, 3]`。另一张偏振表仅关联绿色分量。验证角度 0°、45°、90°、135° 和无滤镜标记。坏点表的空分量列表表示适用于全部分量，核对两条坏行、一条坏列和两个坏点的位置。校正表逐值核对 2×2 增益及偏移，另查两类校正的应用标志。

本轮插件产生可预测的单色测试图，用于验证回调协议。真实编解码器的像素质量、任意第三方插件、多帧重排和所有传感器布局需分别验收。1,024 条元数据样本只验证缓冲区所有权和顺序，不代表同样数量的图像帧或恒定峰值内存。

## Rust 测试及限制

这 22 项由传感器表读写修复后的 Linux x86-64 全特性回归提供。脚本要求每个完整测试名在日志中恰好有一条通过记录，拒绝失败日志。修复后的 C 端读写另按上表验证。

| 类别 | 项数 | 验证边界 |
|---|---:|---|
| [分片文件](../crates/heif-core/tests/sequence.rs) | 1 | AVIF 动画追加顶层 `moof` 后返回 `Unsupported`，避免按旧样本表误读。不支持分片播放。 |
| [音轨导出](../crates/heif-core/tests/sequence/export.rs) | 5 | 合成 `mp4a` 样本保留独立的 48 kHz 时钟，画面循环不会复制音轨。覆盖剪辑时仅补偿一次编码器延迟、多描述重分块和无效编辑失败后的重试。`enca` 或 `sinf` 导出报错。仅验容器数据和时序，不涉及音频编解码。 |
| [解码工作量](../crates/native/sequence_work.rs)及 [AVIF](../crates/heif-avif/tests/sequence.rs)、[HEIC](../crates/heif-heic/tests/sequence.rs) 序列 | 11 | 两种后端各检查四个提交预算边界。无输出时连续提交 32 次后受限，额外输出不会无限放宽限制。AVIF 三帧循环 `u32::MAX` 次可直接定位末轮，另验短编辑与透明、深度同步。HEIC 用 1、2、4 字节 NAL 前缀及单线程、四线程复核末帧排空。 |
| [相机投影与视差](../crates/heif-core/tests/depth.rs)、[静图标定](../crates/heif-core/tests/pair/relationships.rs)及[动态标定](../crates/heif-core/tests/sequence/export.rs) | 5 | 非等焦距、负偏斜、裁剪和八种 EXIF 方向的坐标往返，拒绝非有限坐标和零深度。另验 8/10/12/16 位非线性视差、UUID 标定替换、深度图关联及按编辑后的时间查找标定。 |

初版测试将这 1,536 个单位放在 1,000 Hz 的时间轴上。上游 libheif 配合 Ubuntu 24.04 的 libaom 拒绝该时间基，报 `8/5001`。将影片和轨道时基同时设为 1,536 Hz 后重跑，元数据的每个时长和字节断言保留。此次只修改测试文件，不扩大对低帧率 AV1 的兼容性声明。

## 复跑

按[原生验收流程](release.zh-CN.md)准备原版头文件、启用非压缩图像的原版库和 Rust 库。运行 `bash benchmarks/c-api/native.sh review` 生成 28 条 C 对照。若同一主机已执行 [Linux 条件测试](../tools/compatibility/conditional.sh)，可给脚本传入该次运行的 `workspace.log` 以生成 50 条本地记录。

```sh
work=$(realpath "${C_API_WORK:-target/c-api}")
export LD_LIBRARY_PATH="$work/de265/lib:${LD_LIBRARY_PATH:-}"
python3 benchmarks/c-api/p1310.py \
  --prefix target/libheif-bench/install \
  --extra "$work/extra/libheif/libheif.so.1" \
  --rust "$work/rust/libheif.so.1" \
  --log "$conditional_run/workspace.log" \
  --output "$work/p1310-local.csv"
```
