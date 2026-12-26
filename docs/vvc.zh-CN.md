# P11.6　VVC 静图与动画

[P11.11 后端参数](backend-parameters.zh-CN.md)增加显式兼容入口和无损标志效果查询。严格接口仍拒绝无损请求。

[heif-vvc](../crates/heif-vvc/src/lib.rs) 提供不透明 VVC（H.266）图像和动画的原生平面读写。容器、样本索引、时间线和后端选择由 Rust 处理。对照使用独立构建的 libheif 1.23.7。VVC 输入由本地生成，公开 HEIC 和 AVIF 样本只用于回归其他格式。

## 接口与范围

| Cargo 功能 | 后端 | 本批验证 |
|---|---|---|
| `vvdec` | VVdeC 3.3.0 | 静图和动画解码、延迟排空、帧号和时间跳转 |
| `ffmpeg` | FFmpeg 7.1.5 原生 VVC | 同上，要求 libavcodec ≥ 61.19 且有非实验性 VVC 解码器 |
| `vvenc` | VVenC 1.14.0 | 8/10 位灰度及 4:2:0 编码，帧内、低延迟和重排 |
| `uvg266` | uvg266 0.8.1 | 8 位灰度及 4:2:0 编码，同一进程一次只开一个编码器，重复打开返回 `EncoderBusy` |

默认不链接上述后端。`available_decoders` 枚举实际可用的实现，`Auto` 优先使用 VVdeC，显式指定时保持该选择。静图入口为 `decode_planar_with_backend` 和 `encode_planar`。动画入口为 `SequenceDecoder::with_backend` 和 `SequenceEncoder`。跨格式轨道在 `heif-sequence` 启用 `vvdec` 或 `vvc,ffmpeg` 后通过 `set_vvc_backend` 选择解码器。

- `heif-core` 处理 `vvic` 静图、`vvis` 动画、`vvc1`、`vvcC`、参数集和长度前缀。核对 SPS、样本尺寸和图像数，保留独立图像头及多切片。见[解析用例](../crates/heif-core/tests/vvc.rs)。
- 静图按平面延展右侧和底部，最小编码尺寸为 64×64，按 8 对齐，用 `clap` 保留可见区。动画编码要求同一描述尺寸固定。连续输入三种错误尺寸后可继续写入正确尺寸的帧。
- 解码用包标识检查输出顺序，在描述边界重新初始化，并在轮次结束排空延迟帧。跳转从经校验的随机访问点开始，逐帧解码至目标。重排写入通过原始显示编号取回每帧时长。
- 编码默认质量 50，范围 0–100。以帧内模式为默认，`Gop::LowDelay` 和 `Gop::Unrestricted` 按后端设置。VVenC 用首帧时长推导标称帧率，低于 1 fps 时拒绝编码。无损请求显式返回 `Unsupported`。本批未覆盖多层、子图、派生图、透明及深度辅助轨、独立方向变换和实拍 VVC。4:2:2 与 4:4:4 解码、OPI/DCI 参数集仍需外部样本验证。

## 对照结果

[26 组编码](vvc-encoding.csv)使用确定性生成的 128×128 平面，静图取默认质量和 70，动画取 70。17 组 8 位配置由双方各写一次，9 组 10 位配置由 Rust 写入。所有文件都交给 Rust 和原版的 VVdeC、FFmpeg 解码，再用 FFmpeg 命令行解出同一份 Annex B 码流逐字节核对。灰度只比较亮度，若插件增加色度平面，先检查其全部为中性值。

| 验证 | 结果 |
|---|---|
| [静图与动画互读](vvc-interop.csv) | 86 组，含 40 组静图和 46 组动画。共核对 480 帧输出、880 次按帧号或时间戳跳转。原生像素最大绝对误差为 0，尺寸、位深、每帧时长一致。 |
| [描述切换](vvc-switch.csv) | 6 组均一致。8 位 VVC 切换到不同尺寸的 uvg266、10 位 VVenC 或 HEVC 再切回，共 140 帧、280 次跳转。混合 HEVC 时原版全程指定 FFmpeg。 |
| [非对齐静图](vvc-aperture.csv) | 65×47 的 10 组读回比较均一致。4:2:0 色度尺寸向上取整。不同写入方填充后的编码结果有差异，逐文件核对。 |
| [长度前缀](vvc-lengths.csv) | 1、2、4 字节各测试两种形态和两种解码器。Rust 的 12 组像素一致，原版仅接受 4 字节的 4 组。 |
| [重排专项](vvc-reorder.csv) | 8 组中 6 组时长与像素一致。原版写入的变时长 B 帧文件在两个后端都触发剪辑区间校验，见下文。定帧率与主表部分重叠。 |
| [原版测试](vvc-upstream.csv) | 4 套、5 个根用例、7 次执行、490 项断言全部通过。混合尺寸用例只在 Rust 覆盖了部分插件，状态仍为部分移植。 |

### 延迟解码与颜色

复现上游 [sequence_vvc_decoder_latency](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vvc_decoder_latency.cc#L126)，由原版默认编码器写入 48 张 64×64 灰阶图，媒体时间刻度为 90000，每帧 1 刻度。[四组解码](vvc-latency.csv)覆盖 VVdeC 32、1 线程及 FFmpeg 请求 1、4 线程。每组均核对 294,912 字节原生像素、589,824 字节 RGB、逐帧时长和流结束。原版 FFmpeg 插件未采用请求的线程数。VVdeC 固定解析延迟为 8，避免延迟随线程数增加而超过未输出样本上限。

这组测试在启动解码前还需要完成 VVenC 排空。VVenC 的并行流水线可能暂时没有可用的访问单元，同时 `encodeDone` 仍为假。在 48 帧灰阶输入上曾观测到连续 252 次这样的空返回。[适配层](../crates/heif-vvc/bridge.cc)单独标记该状态，[Rust 封装](../crates/heif-vvc/src/encode.rs)每次等 1 毫秒再用空指针请求下一包，每包最多重试 1,000 次。普通输入只提交一次。原生错误、已结束却仍欠帧、持续无进展均报错，uvg266 行为保持不变。

容器的显式 NCLX 优先。此样本没有容器色彩标记，两种解码器给出的 YUV 相同，原版 VVdeC 按全范围、FFmpeg 按有限范围转换，跨后端 RGB 最大相差 20。Rust 在缺失标记时读取对应解码器的信令和范围，分别与原版同后端比较，最大误差为 0。

### 编码质量、大小和时序

- 17 组双方都能写入的配置中，样本载荷、VCL 切片、解码像素和相对源图的 PSNR 均相同。Rust 整文件比原版大 14 字节（8 组帧内或低延迟动画）、15 字节（8 组静图）或 38 字节（1 组重排动画）。载荷统计不含 `vvcC` 中的参数集。原版 VVenC 插件拒绝 10 位输入，9 组只验证 Rust 写入和双方读取。
- uvg266 的 4 组动画首帧为 100 毫秒。FFmpeg `trace_headers` 独立解析 SPS，Rust 写入的标称帧率为 10/1，原版为 1/10。原版把帧时长和时间刻度直接传给编码器的帧率分子和分母。Rust 按库接口修正顺序，两边容器读回均为 100、250、400、33 毫秒，循环两轮。
- 变时长重排输入的前三帧应为 100、250、400 毫秒。原版写入后读回为 478、33、250 毫秒，FFprobe 读取的最早包 PTS 为 427 毫秒，剪辑起点落在有效媒体之前。Rust 返回 `edit outside media`，无部分输出。忽略编辑列表，单独提取码流后，FFmpeg 像素与原版一致。Rust 写出的同组文件两边均按正确顺序完成两轮。帧时长和包 PTS 详见重排表。
- [无损请求](vvc-lossless.csv)单独验收。原版 VVenC 产物为 8,784 字节，最大重建误差 49，PSNR 29.7032 dB。原版 uvg266 产物为 29,181 字节，两个读取方的 VVdeC 和 FFmpeg 均返回解码错误，无有效输出。当前两种编码器都不声明无损能力。

### 既有样本

本批沿用 [106 份公开 HEIC](heic-public.csv) 与 [251 份官方 AVIF](avif-official.csv) 的既有口径，包括透明图、动画、跳转和重排。13 张结果表共 1,918 行，与仓库基线逐字节一致。另复跑 [AVC](avc.zh-CN.md) 的 124 组互读、53 组编码与 2,480 次跳转，覆盖共享 NAL 读写逻辑。

## 复现

使用小端 Linux、C++17、CMake、pkg-config、Rust 1.85 或更高、Python 3 和带 VVC 解码器的 FFmpeg 命令行。先按[原版基准](../benchmarks/libheif/build.sh)安装构建依赖，另需 libavcodec、libavutil 开发文件和混合轨所需的 AV1、HEVC 编解码依赖。以下命令从仓库根目录执行。

```bash
bash benchmarks/sequence/build-vvc-deps.sh
bash benchmarks/sequence/build-vvc.sh
python3 benchmarks/sequence/vvc.py --check

export PKG_CONFIG_PATH="$PWD/target/vvc/deps/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$PWD/target/vvc/deps/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
cargo test --locked -p heif-core --test vvc
cargo test --locked -p heif-vvc --all-features
```

[依赖构建脚本](../benchmarks/sequence/build-vvc-deps.sh)按版本和 SHA-256 校验源码，安装到 `target/vvc/deps`。[参考构建](../benchmarks/sequence/build-vvc.sh)启用原版插件并运行四组上游测试。[对照程序](../benchmarks/sequence/vvc.py)校验像素、帧序、时长和文件大小。若修改 `VVC_WORK`，需同时传 `--work` 并调整环境路径。不同编码器版本、平台和编译参数可能影响压缩字节，请单独核查差异。

[VVdeC](https://github.com/fraunhoferhhi/vvdec/blob/v3.3.0/LICENSE.txt) 和 [VVenC](https://github.com/fraunhoferhhi/vvenc/blob/v1.14.0/LICENSE.txt) 使用 Clear BSD，另见 [uvg266 许可](https://github.com/ultravideo/uvg266/blob/v0.8.1/LICENSE)及 [FFmpeg 构建许可](https://ffmpeg.org/legal.html)。分发前需按实际构建检查依赖许可和 VVC 专利授权。
