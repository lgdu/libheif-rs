# P18.4　浏览器 HEIC 分片播放、异步 Alpha 与 ICC v4

[代码版本](https://github.com/lgdu/libheif-rs/commit/a7ed5365054ffe8af2c448f411e3424ba3d4e781) · [用户接口](p174-web.zh-CN.md#在-worker-中选轨) · [逐帧结果](p18/web-intervals.csv) · [预算与案例](p18/web-cases.csv) · [浏览器内存](p18/web-memory.csv)

本轮只扩展独立软件解码器。沿用 `createHeicStillDecoder` 和 `createHeicAnimationDecoder`，应用无需增加开关。解码器采用 Rust 1.85.0 的 wasm32-unknown-unknown 构建和 libde265-rs 0.1.2 正式源包。原生 WebCodecs 桥仍不接收辅助轨。

## 不同采样频率的透明动画

[选轨入口](../crates/heif-core/src/sequence/tracks.rs)把主图与 Alpha 分开返回。对需要逐帧一一对应的调用者，原有 `heic_track` 校验保持不变。独立采样要求轨道引用、标称尺寸、播放次数、轨道时长和首轮实际时长一致。实际时长按各自时间刻度用整数交叉相乘比较。深度轨和缩略图仍执行原校验。

[播放实现](../crates/heif-webcodecs/src/software/movie.rs)先重建每轨的显示顺序，再合并两轨的微秒边界。任一轨更新时输出新的 RGBA8 区间，相同边界只计一次。Alpha 跨过主图切换点时继续使用当前蒙版。主图跨越多个蒙版时保存未反预乘的原始颜色，每次覆盖率变化都重新合成。正式解码前逐区间检查尺寸、`maxFrames` 和 `maxTotalOutputBytes`。

例如 10 位样例在 334 ms 内有 9 个主图样本和 11 个 Alpha 样本。两轨的内部边界不重合，最终输出 19 帧。每帧 64 × 64 × 4 字节，整轮恰好 311296 字节。帧数上限降到 18 或总字节上限降到 311295 均在第一帧前返回 `limit`。

完整分片文件沿用核心的 `moof` 索引。分片边界允许跨越 B 帧引用，不在每个分片重新初始化解码器。仍需完整输入、连续零起点、单轮正向播放、每个样本均有显示输出、两轨每个重叠区间尺寸一致。尚未覆盖浏览器增量接收、间隙、倒放、跨编码格式切换和异尺寸 Alpha。时间戳输出精度为微秒，舍入到同一微秒的跨轨边界会合并。

## RGB 输入的 ICC v4

`colorSpace: "srgb"` 新增 [lutAToBType](../crates/heif-webcodecs/src/software/lut.rs) 即 `mAB `。按 A 曲线、三维 CLUT、M 曲线、带偏移量的 3 × 3 矩阵和 B 曲线顺序执行。A 与 CLUT、M 与矩阵必须成对存在，B 必需。各轴可独立选择 2 至 65 个节点。支持 8 位或 16 位表值、四面体插值、采样及参数曲线、XYZ 与 Lab PCS。检查偏移、曲线尺寸和各阶段范围后才转换，保留 Alpha。首选 A2B1，其次 A2B0。D2B、CMYK、反向 mBA 和 HDR 色调映射仍在范围外。

## 对照结果

[脚本](../benchmarks/sequence/web_intervals.py)使用本地合成的双轨样例。异步样例两条轨的时钟分别为 1000 和 2000 Hz，主图均为 9 帧。8 位 Alpha 为 5 帧，10 位 Alpha 为 11 帧。每个深度各覆盖等拍、异步及带 `prem` 的异步播放，分别验证平坦文件和按 35 个电影刻度切出的 7 至 8 个分片。FFprobe 确认 12 个文件的主图和 Alpha 轨均有 B 帧。

原版 libheif 1.23.7 与 libde265 1.1.3 分别解码两份等拍源文件。Python 按两条时间轴取颜色和覆盖率，在 `prem` 样例上独立计算反预乘。原版直接打开这批分片时拒绝零条目的 `stsc`。直接读取 8 位异步文件时提前到达序列末尾，10 位文件按主图数量读取 9 帧，未产生 19 个显示区间。表中的目标像素与时长来自源文件的独立组合。

Node.js、Chromium、Firefox 各执行 28 项，输出 193 帧，三个运行时的摘要、时序和线性内存读数一致。

* 12 组动画共 160 帧，逐帧尺寸、像素和时间均与独立组合一致。8 位异步动画每轮 12 帧，10 位每轮 19 帧。分片版通过复用选项只使用一个输出数组。
* 8 份 ICC v4 样例采用 7 × 9 × 11 非等轴 CLUT，覆盖两种精度、两种 PCS 和有无仿射阶段。参考由原版解码后再经 Pillow 与 LittleCMS 相对色度转换得到，关闭优化。各组 RGB 单通道最大绝对误差为 1，Alpha 完全一致。
* 公开 640 × 480 序列的 24 帧和 8064 × 6048 的 Grid 静图与参考摘要一致。4 项预算不足和 2 项 Alpha 轨时长不匹配均在首帧前拒绝。

另复测 106 份公开 HEIC 的 [WebCodecs 容器解析](web-public.csv)。48 份可提交、56 份超出支持范围、2 份无效。对其中 105 份非动画输入用 Node.js 跑软件解码，101 份的尺寸及像素摘要和 4 份拒绝状态与 [P15 基线](p15/web-software.csv)一致。Rust 17 项测试和 Node.js 21 项测试全部通过。

另外复跑 P17.4 的 46 项，每个运行时含重复测试共输出 341 帧。旧脚本 `web_tracks.py --check` 要求线性内存和原表完全相同，本轮在这项检查报差异。逐字段核对两张输出表后，仅 `alpha8` 和 `alpha8-reuse` 的最后 3 帧及对应峰值各减少 64 KiB，从 4456448 字节降到 4390912 字节。像素、时序、预算、缓冲数量及其余稳定字段均相同。[全部差异](p18/web-p17-delta.csv)保留原表的零基帧号，按旧脚本口径跳过首次交付时间和运行时版本。

## 浏览器内存

下表使用 MiB。每行都重新启动浏览器、创建本地测试页面，从调用页面播放逻辑前一直采样到像素摘要校验结束。测试过程包含模块编译、Worker、消息传输和校验。动画还包含 Canvas 读回。Firefox 与 Chromium 的进程模型不同，数据来自共享 Linux x86-64 环境的单次运行。

| 浏览器 | 场景 | Wasm 线性内存 | 主进程峰值 | 最大单进程峰值 | 进程树初始 RSS | 进程树采样峰值 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Chromium 156.0.8078.79 | 10 位异步分片 | 4.25 | 140.40 | 140.40 | 515.72 | 572.72 |
| Chromium 156.0.8078.79 | 16 位 mAB Lab | 4.12 | 139.81 | 139.81 | 510.12 | 556.98 |
| Chromium 156.0.8078.79 | 公开 24 帧 | 8.69 | 140.79 | 140.79 | 509.89 | 602.52 |
| Chromium 156.0.8078.79 | 48 MP Grid | 198.00 | 175.07 | 651.85 | 509.02 | 1145.05 |
| Firefox 153.0 | 10 位异步分片 | 4.25 | 331.27 | 331.27 | 586.65 | 694.90 |
| Firefox 153.0 | 16 位 mAB Lab | 4.12 | 328.47 | 328.47 | 598.89 | 682.18 |
| Firefox 153.0 | 公开 24 帧 | 8.69 | 331.81 | 331.81 | 591.91 | 756.13 |
| Firefox 153.0 | 48 MP Grid | 198.00 | 393.32 | 685.00 | 603.77 | 1227.12 |

Wasm 列取每帧交付时 `memory.buffer.byteLength` 的最大值。主进程和最大单进程列读取 Linux `VmHWM`，覆盖进程从启动起的历史峰值。进程树列在每次扫描时累加浏览器及其全部后代的 `VmRSS`，排除 Playwright 驱动和 Python。两次扫描间等待 5 ms，短峰可能漏采，共享页会重复计数。Wasm 内存已位于浏览器进程内，不能再加到 RSS 上。页面初始占用及数据副本都会影响进程峰值。

## 复现

沿用 [P17.4 构建和数据准备](p174-web.zh-CN.md#复现)，在 Linux 上另需 psutil 和 FFprobe。重跑旧用例时，P17.4 最后一条 `web_tracks.py` 命令去掉 `--check`，可将差异与上表核对。使用已缓存的公开样本和原版参考程序，原图不写入仓库。

```sh
rustc --edition=2024 --crate-name heif_core --crate-type rlib \
  crates/heif-core/src/lib.rs -o "$WEB_WORK/libheif_core.rlib"
rustc --edition=2024 --extern heif_core="$WEB_WORK/libheif_core.rlib" \
  benchmarks/sequence/web_fragment.rs -o "$WEB_WORK/web_fragment"
python3 benchmarks/sequence/web_intervals.py --work "$WEB_WORK" \
  --chromium /usr/bin/chromium --check
```

`--check` 比较摘要、时序、线性内存、误差、状态和输出缓冲数量，跳过运行时版本、首次交付时间和浏览器 RSS 数值。跨工具链复测时可省略该参数，查看生成的三张 CSV。

## 开发包核验

`heic-software-development.zip` 通过 [打包程序](../benchmarks/sequence/package_web_software.py)从提交 `a7ed5365054ffe8af2c448f411e3424ba3d4e781` 单独提取源代码，在临时目录重建。Wasm 与 JavaScript 逐字节匹配受测版本，压缩包内的 11 项 SHA-256 校验通过。包内包含编译所需源码、许可证、使用示例与离线重建说明，未附测试图片。

| 文件 | SHA-256 |
| --- | --- |
| `heif_software.wasm` | `862b0a63663460c0283aa4abb322a003b347b044a4c9de7d5c38f000929e187e` |
| `heic-software-development.zip` | `21ce4bf8151f28893cccadd574896715902973f6a0612b8d04eb5eaa99a1457e` |
