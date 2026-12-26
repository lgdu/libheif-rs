# P11.5　AVC 静图与动画

[P11.12 透传对照](x264-parameters.csv)覆盖 56 组。参数按顺序生效，序列可使用独立 SPS/PPS。Rust 保持逐行限制，拒绝 `interlaced` 和 `fake-interlaced`。

已接入 OpenH264、FFmpeg 解码和 x264 编码。对照 libheif 1.23.7，**53 组编码的图像切片一致，124 组双向互读的有效像素与时长一致**。重排另有两类已知差异，会影响选用的解码器和外部文件的可读性。三个组合均记为部分实现。

## 使用范围

| 场景 | 接口与约束 |
|---|---|
| 静图 | `heif_avc::decode_planar`、`decode_planar_with_backend`、`encode_planar`。`avci` 文件中的 `avc1` 主图使用独立 `avcC`。写入奇数尺寸或小图时复制边缘到至少 64×64 的偶数尺寸，用 `clap` 恢复有效区域。 |
| 动画 | `SequenceEncoder`、`SequenceDecoder`、`AvcTrack`。`avcs` 文件支持 I/P/B 帧、变时长、循环、排空、按帧号或时间戳跳转。编码要求每边至少 64 且为偶数。 |
| 混合轨 | 启用 `heif-sequence/avc`，可用 `set_avc_backend` 指定解码器。切换描述或实际后端时重建解码状态。跳转从同一描述内可独立解码的 IDR 开始，校验同步标志与实际切片，避免从重排组中间启动。 |
| 后端 | `heif-avc` 默认启用 `openh264`，限 8 位灰度和 4:2:0。启用 `ffmpeg` 后自动选择优先使用 FFmpeg，支持 8/10 位灰度、4:2:0、4:2:2、4:4:4。显式请求不会静默换库。`x264` 为独立可选功能。 |

需读取外部重排轨时建议启用 `ffmpeg`。显式指定 OpenH264 且轨道有合成偏移时，另开 FFmpeg 解码器，按帧核对有效行，增加解码开销。未编译 FFmpeg 或重建不一致时返回 `UnverifiedReconstruction`。仅配置 OpenH264 时仍能使用支持的普通静图和无重排轨。

`heif-core` 解析 SPS、PPS、尺寸和裁剪单位，区分多切片与多图像。拒绝截断的长度字段、嵌入起始码、带内参数集和描述尺寸矛盾。当前范围限逐行、不透明图像，未打通隔行像素解码、`avc3`、方向变换、派生图、透明与深度辅助轨。[P11.11](backend-parameters.zh-CN.md) 增加 `X264Parameters` 和可信 `x264:*` 透传。未提供动态插件加载。

## 互读与编码

本轮在 Linux x86-64 使用 libheif 1.23.7 独立扩展构建、FFmpeg 7.1.5（libavcodec 61.19.101）、OpenH264 2.6.0 和 x264 r3108。测试按确定性公式生成原生平面，未使用私人图像。每个写入方产生的文件都由 Rust 和原版插件读取，再将同一压缩样本转为 Annex B 交给 FFmpeg 命令行。时间由容器读取，裸流仅作像素验证。

| 记录 | 结果 |
|---|---|
| [双向互读](avc-interop.csv) | Rust 和原版各写入 62 组。FFmpeg 106 组、OpenH264 18 组。62 张静图和 62 组十帧动画播放两轮，共 1,302 帧，逐帧比较，2,480 次按帧与时间跳转通过。 |
| [编码质量与大小](avc-encoding.csv) | 26 组静图的压缩包逐字节一致，Rust 整文件大 16 字节。27 组动画的 VCL 切片相同，辅助数据有差异，Rust 压缩包合计少 527–668 字节，整文件少 488–629 字节。53 组重建像素、PSNR 均一致，包含 10 组 QP 0 无损。 |
| [奇数裁剪](avc-aperture.csv) | 65×47 的 4:2:0 静图，含 8/10 位、质量 70 和无损。10 组对照的裁剪输出一致，分别为 4,639 和 9,278 字节。 |
| [多描述切换](avc-switch.csv) | AVC 变尺寸、AVC 8→10→8 位、AVC→HEVC→AVC，5 组共 152 帧、304 次跳转一致。混合编码轨在原版统一选 FFmpeg，Rust 可单独指定 AVC 后端。 |
| [上游测试](avc-upstream.csv) | 原版 `avc_box` 5 个根用例、8 次执行、38 个断言通过。[Rust 对照](../crates/heif-core/tests/avc.rs)覆盖全部 5 个根用例和 5 个分支。[P11.10](codec-tests.zh-CN.md) 补齐 `avcC` 文本转储与流内 SPS 尺寸检查。 |

主表中 30 组灰度读回带有原版额外生成的中性 4:2:0 色度。脚本逐样本核实中性值后比较 Y，标记 `neutral-420`。Rust 保留单平面。PSNR 对输入的全部有效样本计算，`inf` 表示无损。主表和专项有交集，各表独立计数。编码速度和内存留给编码专项。

## 已知差异

1. **变时长 B 帧。** [重排专项](avc-reorder.csv)逐包用 ffprobe 核对 PTS。Rust 根据累计显示时长计算 `ctts`。原版在本组变帧率写入中按帧序差和单个时长计算偏移，8 位文件预期前四帧时长为 `100 250 400 33`，实际读回为 `100 400 250 33`。Rust 对 5 组与解码器返回的帧序矛盾的轨道报错。Rust 写出的相同时长由原版读回正确。
2. **OpenH264 的 B 帧像素。** 在 8 位 4:2:0 测试图中，启用 B 帧 8×8 子分区时，第 2、8 帧最大绝对误差为 156。FFmpeg 与 x264 导出的编码器重建像素一致。`b-safe` 关闭这一分区后，同组输入差异消失。Rust 默认 `bframes=0`、`b_subpartitions=false`。启用 B 帧也默认保持分区关闭。18 条重排记录中，10 条互读一致，5 条因顺序错误拒绝，另 3 条因像素差异拒绝。有一条同时存在两种差异，按最先发现的顺序错误记录。
3. **[无损开关](avc-lossless.csv)。** 原版 x264 插件单独设置无损标志的输出与默认质量文件相同，8/10 位最大绝对误差分别为 20 和 260。原版显式传 `x264:qp=0` 与 Rust 的 `lossless=true` 都逐样本还原。Rust 默认质量 50，预设 `slow`，调优 `ssim`。
4. **[长度前缀](avc-lengths.csv)。** Rust 在 `avcC` 声明的 1、2、4 字节长度下输出一致。原版对两种短前缀的静图和动画共 8 组报 NAL 长度错误。写入默认使用 4 字节。

## 复现

准备 [原版构建依赖](../benchmarks/libheif/build.sh)及 FFmpeg 命令行、`libavcodec-dev`、`libavutil-dev`、`libopenh264-dev`、支持 8/10 位的 `libx264-dev`。运行下列命令。

```sh
cargo test --locked -p heif-core --test avc
cargo test --locked -p heif-avc --all-features
bash benchmarks/sequence/build-avc.sh
python3 benchmarks/sequence/avc.py --check
```

[构建脚本](../benchmarks/sequence/build-avc.sh)将扩展构建放在 `target/avc`，不改默认参考库。可设置 `AVC_WORK` 并给 [对照脚本](../benchmarks/sequence/avc.py)传对应的 `--work`。`--check` 要求与上述版本的 CSV 逐字节一致。更换库版本时，先去掉该选项，在工作目录检查新结果。配置、文件字节数及已知差异可能随版本改变。

项目代码按 LGPL-3.0-or-later 发布。可选 x264 涉及 GPL 或商业授权，发布带编解码器的二进制前需另外核对链接、分发与 AVC 专利许可。仓库不分发编解码器二进制及测试图像。
