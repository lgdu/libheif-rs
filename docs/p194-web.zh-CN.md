# P19.4　浏览器 HEIC 透明动画编辑、ICC v4 和内存

[代码](https://github.com/lgdu/libheif-rs/commit/6d09af37386850626c59c09e9e5ce23c19dfcdf1) · [逐帧对照](p19/web-intervals.csv) · [案例及限额](p19/web-cases.csv) · [软件内存](p19/web-memory.csv) · [原生内存](p19/web-native-memory.csv)

需要异步 Alpha、编辑列表或指定 sRGB 显示时，使用 [Worker 中的软件解码接口](p174-web.zh-CN.md#在-worker-中选轨)。原生 WebCodecs 路径仍面向可直接提交的 HEVC 码流。即使浏览器声明支持 HEVC，应用也应处理实际解码失败。

## 时间轴与像素

[编辑窗口](../crates/heif-webcodecs/src/software/edits.rs)分别按两条轨的播放次序和描述边界组织输入。每次从当前描述的起点重新开始，校验首样本的 IRAP，保留所需的预读和引用帧。前一段排空后再切配置。倒放按目标帧重解码有界前缀，节省整组图片的缓存空间，代价是重复计算。首轮每轨累计最多提交 100,000 个样本，双轨共用 256 MiB 压缩数据和配置预算，重复提交也计入。

[播放实现](../crates/heif-webcodecs/src/software/movie.rs)合并两轨在电影时间轴上的微秒边界。空白段不生成画面，下一帧保留实际起点。合成前检查双方的显示覆盖和尺寸，遇到不匹配的间隙直接拒绝。沿用 `maxFrames` 和 `maxTotalOutputBytes`，在交付第一帧前计算切分后的输出总量。

[测试](../benchmarks/sequence/web_edited.py)从原版 libheif 1.23.7 和 libde265 1.1.3 解出的两套等拍 RGBA8 中独立取颜色和 Alpha，将 8 位、10 位源分别在第二个同步点拼接。主轨为 1000 Hz、9 个样本，Alpha 为 2000 Hz、11 个样本，分别在 242 ms 和 208 ms 切换。Python 用整数微秒计算时间区间并独立反预乘。原版只提供源像素，不作为复合编辑顺序的判断依据。

| 场景 | 每种运行时的用例数 | 每例输出 |
| --- | ---: | ---: |
| 异步切换，平坦或分片，非预乘或预乘 | 4 | 19 帧 |
| 同上，叠加空白、2 倍速截取、定格、倒放和正向截取 | 4 | 26 帧 |
| 显示帧数或总输出字节少 1 | 4 | 0 帧，`limit` |
| Alpha 比主图提前 1 ms 开始 | 2 | 0 帧，`invalid` |
| ICC v4.3 RGB 输入 | 4 | 1 帧 |
| 公开 HEIC 动画 | 1 | 24 帧 |

每个运行时共 19 例、208 帧。Node.js、Chromium 和 Firefox 的动画帧时间戳、时长及 RGBA8 都与参照完全一致。分片使用输出缓冲复用，平坦文件保留逐帧独立缓冲。浏览器用 Worker 播放，透明画面在 Canvas 读回时单独核对覆盖率。

适用范围仍为完整文件和首轮播放。要求重叠区间尺寸一致，且底层能按输入样本逐张返回图片。尚不支持按网络分块增量解码、跨编码格式切换或异尺寸 Alpha。超长倒放可能先达到累计输入上限。

## ICC 浮点管线

`colorSpace: "srgb"` 新增 [multiProcessElementsType](../crates/heif-webcodecs/src/software/mpet.rs)。三通道 RGB 输入支持 `cvst` 单段 0 型幂函数、`matf` 带偏置的 3 × 3 仿射变换、`clut` 浮点表四面体插值以及 XYZ 和 Lab PCS。优先级为 D2B1、A2B1、D2B0、A2B0。限制为最多 16 个元素，每轴 2 至 65 个节点。拒绝部分重叠的记录、非有限值、截断数据与不支持的元素。多段曲线、CMYK、反向输出配置和 HDR 色调映射仍在范围外。

实测 D2B1 单段曲线接矩阵或 9³ 浮点 CLUT，分别输出 XYZ 和 Lab。逐字节对照 LittleCMS 的相对比色转换，关闭变换优化。四幅 128 × 64 图像每个运行时共 1,495 个 RGB 字节相差 1，最大误差 1，Alpha 无变化。D2B0 回退未归入上述实测覆盖。

## 原生解码

[能力测试](webcodecs.csv)在 Linux x86-64 上覆盖 9 个输入、3 种加速偏好。Chromium 156.0.8078.79 和 Firefox 153.0 的默认配置各有 27 次探测，均不支持 HEVC。设置 Firefox 的 `dom.media.webcodecs.h265.enabled` 后 27 次均成功解码。加速偏好只是请求值，无法据此确认浏览器使用了硬件。

106 份[公开 HEIC](web-public.csv)中，48 份可经原生桥提交，56 份超出容器支持范围，2 份无效。[启用 HEVC 后的 Firefox](web-playback.csv)对 48 份都报告支持，39 份静图与原版 WebCodecs 参照逐字节一致，1 份动画读出 24 帧，8 份单色静图在实际解码时失败。上述三张表与本轮输出文件逐字节一致。浏览器原生实测后，原生桥将内部单轨规划函数合并进调用处。最终重建的 Wasm 与实测二进制不同，重新对照 106 份公开输入及 9 个测试输入，115 份解复用结果（包括配置、载荷、时间戳或错误）逐项相同。浏览器原生内存为合并前的测量值。

软件路径另在 Node.js 上复测 105 份非动画输入，101 份解出，2 份超范围，2 份无效，尺寸、摘要和状态与 [P15 对照表](p15/web-software.csv)一致。

另在 Node.js 复跑 [P18.4 旧用例](p18/web-cases.csv)，保留[本轮用例峰值和每帧对照](p19/web-legacy-node.csv)，28 例、193 帧。像素、时序、状态和输出缓冲数量一致。排除运行时版本与首次交付时间后，仅 `sync8-fragmented` 的第 6、7、8 帧以及 `split8`、`prem8` 各自的第 1 帧（编号从 0 开始）共 5 帧的 Wasm 线性内存从 4,390,912 字节升至 4,456,448 字节，多一页 64 KiB。其中只有 `sync8-fragmented` 的整例峰值升高。因此旧版逐字段 `--check` 对内存列会报差异，原始 P18 对照表保持不变。

## 真实浏览器内存

单位为 MiB。下表分别列出冷启动浏览器的初始占用和测试期间的采样峰值。

| 浏览器 | 场景 | 输出帧数 | Wasm 线性内存 | 进程树初始 RSS | 进程树采样峰值 |
| --- | --- | ---: | ---: | ---: | ---: |
| Chromium | 原生能力探测 | 0 | 未测 | 511.16 | 523.02 |
| Firefox | 原生能力探测 | 0 | 未测 | 606.77 | 634.22 |
| Firefox 开启 HEVC | 原生 24 帧 | 24 | 未测 | 598.00 | 684.29 |
| Chromium | 软件异步切换分片 | 19 | 4.25 | 512.41 | 557.07 |
| Chromium | 软件预乘编辑分片 | 26 | 4.25 | 510.05 | 565.78 |
| Chromium | 软件浮点 Lab CLUT | 1 | 4.12 | 505.82 | 557.60 |
| Chromium | 软件 24 帧 | 24 | 8.69 | 510.69 | 629.55 |
| Firefox | 软件异步切换分片 | 19 | 4.25 | 599.84 | 679.88 |
| Firefox | 软件预乘编辑分片 | 26 | 4.25 | 604.53 | 669.68 |
| Firefox | 软件浮点 Lab CLUT | 1 | 4.12 | 608.79 | 692.02 |
| Firefox | 软件 24 帧 | 24 | 8.69 | 597.82 | 711.39 |

每行单独启动一个浏览器。进程树 RSS 为同一轮扫描中浏览器及其后代的 Linux `VmRSS` 总和，排除 Python 和 Playwright 驱动。每轮相隔至少 5 ms，可能遗漏短峰，共享页会重复计算。Wasm 线性内存取各输出帧所见的最大值，已计入浏览器 RSS。原始表还列出主进程和最大单进程的历史 `VmHWM`。

原生路径使用默认加速偏好，包含探测、解码和输出时序检查。默认无支持的两组只测探测，未产生图片。软件路径包含模块加载、Worker、画布回读和摘要校验。两条路径的工作量和进程模型不同，数据只说明本次完整场景的占用，不用于判断解码器本身的节省比例。

## 复现

沿用 [P18.4 的构建及样本准备](p184-web.zh-CN.md#复现)，生成 `web_animation`、`web_fragment` 和 `fixtures`，使用 Rust 1.85.0、libde265-rs 0.1.2 源码及已缓存公开样本。设置 `WEB_WORK` 指向本地工作目录，`CHROMIUM` 指向浏览器。

```sh
bash benchmarks/sequence/build-webcodecs.sh
bash benchmarks/sequence/build-web-software.sh
python3 benchmarks/sequence/web_public.py --work "$WEB_WORK" --check
python3 benchmarks/sequence/webcodecs.py --work "$WEB_WORK" --public
python3 benchmarks/sequence/webcodecs.py --work "$WEB_WORK" --memory-only
python3 benchmarks/sequence/web_software.py --work "$WEB_WORK" --node-only
python3 benchmarks/sequence/web_intervals.py --work "$WEB_WORK" --legacy-node --check
python3 benchmarks/sequence/web_intervals.py --work "$WEB_WORK" --edited --check
```

`--legacy-node --check` 单独复核 P18 用例。先与 P18 原表逐字段比较像素、时序、状态和预算。再将本轮逐例峰值及逐帧内存连同两套数值的差额，和固定的 P19 对照表逐字节比较。只有表中指定的用例和帧允许增加一页，其余观察值也必须完全一致。不带模式参数的 P18 检查仍按原表执行。

`--edited --check` 检查新增场景的逐帧记录和用例表。两套检查均跳过运行时版本、首次交付时间及进程 RSS。不同构建环境可能影响线性内存，跨工具链对照可去掉 `--check` 后单独核对。
