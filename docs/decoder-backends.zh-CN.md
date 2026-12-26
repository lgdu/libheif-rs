# P11.0–1　HEIC 和 AVIF 解码后端

Linux x86-64 上用 libheif 1.23.7 的内建插件做对照。短流、延迟排空、跨块、换描述和循环的 [114 组对照](decoder-interop.csv)全部一致。原有 106 条 HEIC 集合路径、251 条官方 AVIF 路径未出现新增回归。替代解码器仍有[静图差异](decoder-differences.csv)。

## 选择方式

| 包 | Auto | 可选功能 | 显式请求 | 本次实际实现 |
|---|---|---|---|---|
| heif-avif | dav1d 1.5.1 | libaom-decoder | `Libaom` | libaom v3.12.1 |
| heif-avif | dav1d 1.5.1 | ffmpeg | `Ffmpeg` | FFmpeg 7.1.5 的 libdav1d |
| heif-heic | libde265 1.1.3 | ffmpeg | `Ffmpeg` | FFmpeg 7.1.5 的 hevc |

`available_decoders()` 将默认解码器列在首位。`decoder_info(request)` 返回实际后端、实现名和版本。显式选择不回退。选错格式返回 `Unsupported`，未启用或运行库未注册返回 `BackendUnavailable`，原生调用失败返回 `Backend`。FFmpeg 按 codec ID 在 libavcodec 中查找实现，本次 AV1 与默认路径共用 dav1d 解码算法，额外验证了 FFmpeg 的包、帧和排空接口。版本字段记录 FFmpeg 发行版本。[P11.10](codec-tests.zh-CN.md) 在静图提交前由 Rust 核对流内尺寸。AV1 非默认操作点仍由 dav1d 验证并按选中图层的尺寸限制输出。

`heif-avif` 的 `libaom-decoder` 与 `encode` 可独立启用。`heif-sequence` 转发同名开关。所有新增开关默认关闭，原有使用方式不变。静图调用 `decode_planar_with_backend` 或 `decode_with_backend`。动画示例使用 `heif-avif` 的 `libaom-decoder` 功能。

```rust
use heif_avif::{DecoderBackend, SequenceDecoder};
use heif_core::SequenceDecodingOptions;

fn read(file: &[u8]) -> Result<(), heif_avif::DecodeError> {
    let backend = DecoderBackend::Libaom;
    let info = heif_avif::decoder_info(backend)?;
    eprintln!("{} {}", info.implementation, info.version);
    let opts = SequenceDecodingOptions {
        max_plays: 2,
        num_codec_threads: 4,
        ..Default::default()
    };
    for frame in SequenceDecoder::with_backend(file, opts, backend)? {
        let f = frame?;
        println!("{} {} {}", f.play_index, f.pts, f.duration);
    }
    Ok(())
}
```

- 静图支持不透明编码项、Grid、iden 和 iovl，复用原生平面变换和 RGB8 转换。单测覆盖 8、10、12 位，单色及 4:2:0、4:2:2、4:4:4。解码时检查声明的位深、采样、尺寸、平面步长和样本顺序。具体支持取决于原生库构建。
- `SequenceDecoder::from_track_with_backend` 可从已校验轨道开始。主轨、Alpha、深度各有独立上下文。`heif_sequence::SequenceDecoder::with_backends` 使用 `DecoderBackends { av1, hevc }` 为跨编码描述分别选取实现。混合测试对 3×2 种选择验证跨格式、跨尺寸和位深的倒放、跳转与辅助轨同步。
- 先收输出，缺输入时送包。HEVC 参数集与首个访问单元合并，按原始样本标记核对重排结果。AV1 允许延迟输出并限制在途包数。完整解码段只发送一次结束信号，核查末帧及 EOF，描述切换和重播重新创建原生上下文。跳转按同步点重建。dav1d 专属帧延迟参数不能用于其他实现。
- 独立透明静图、HDR 合成、显式 AV1 空间层和操作点继续使用原有接口。硬件加速、动态插件装载、C ABI 和替代编码器尚未验收。FFmpeg 的分发许可取决于实际构建开关和链接库。发布前仍需按目标平台复核许可及编解码专利条件。

## 单包排空

用一幅 64×64 无损图像追踪原生解码器的输出时机。[单包测试](../crates/native/sequence_encode_tests.rs)在发送 EOF 前后分别取帧，核对原始包标记与完整平面。下面的数字按本机实测记录。不同版本可调整缓冲时机，所以测试要求前后合计恰好一帧，并拒绝再次排空或追加数据。

| 后端 | 1 线程，EOF 前 / 后 | 4 线程，EOF 前 / 后 |
|---|---|---|
| libaom AV1 | 1 / 0 | 1 / 0 |
| FFmpeg AV1 | 1 / 0 | 0 / 1 |
| FFmpeg HEVC | 1 / 0 | 0 / 1 |

## 原版互操作

将[原版变帧率测试](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_vfr_durations.cc)编入独立构建，枚举解码插件并显式设置 `decoder_id`。原版 3 个根用例均通过，没有跳过。P10 的最小构建及其历史报告保持不变。L219 的同描述与不同描述两条路径以及 L240 的 FFmpeg 排空用例已补齐，覆盖 L225、226、242、259、262 五条参数分支。

| 输入 | 组合 | 核对结果 |
|---|---:|---|
| Rust 无损 4:2:0 静图 | 3 后端组合 × 2 种线程设置 × 3 种位深 | 18 组。Rust、原版和源平面的可见字节完全一致 |
| 原版生成的动画 | 3 × 2 × 4 种布局 × 2 种播放轮数 × 2 种编辑处理方式 | 96 组，共 300 帧。原生平面和逐帧时长完全一致 |

线程设置为 1 和 4。短流为 100 刻度，帧间、双块同描述和双块切换描述为 100、250、400 刻度。应用编辑时播放一轮或两轮，忽略编辑只读一轮。Rust 另核对累计 PTS、重复读取 EOF 和原版非短流的 RGB 首像素灰阶断言，允许每通道 ±3。CSV 的 SHA-256 覆盖逐帧小端时长与可见平面，静图只覆盖平面。合成素材由测试现场生成。

## 公开样本

**原有入口与原版对照**　按 [P10 清单](p10-regression.csv)重跑公开集合和 P10.1–7，13 张表共 1,918 行与基线逐字节一致。按路径计数，跨仓库的重复内容保留。

- [HEIC](heic-public.csv) 共 106 条路径，207 项检查中 203 项一致，3 个负例双方拒读，1 个 AVIF 对照件由原版通用入口读出。另核对源位深 101/101。
- [AVIF](avif-official.csv) 共 251 条路径，主图 247 条一致，3 条双方拒读，1 条仅 Rust 能读。额外核对增益图和 HDR、透明度、动画、编辑和随机访问。

**替代后端与 Rust 默认路径对照**　[动画](decoder-tracks.csv)采用 1 和 4 线程，最多两轮。11 条 AVIF 动画路径分别用 libaom 和 FFmpeg，1 条 HEIC 动画用 FFmpeg，共 46 组，逐帧比较 1,364 个输出位置的源样本号、PTS、时长、主图和辅助平面、色彩字段。42 组正常结束，4 组在缺少可显示 Alpha 的同一负例上均交付首帧后拒读。包含重播的计数与 P10 的首轮帧数分开。

[主图](decoder-public.csv)统一调用不透明原生平面入口，每个路径和后端组合启动独立进程，比较尺寸、格式、字节与色彩字段。此入口会拒绝独立 Alpha，双方拒读包含接口不适用的输入，不能按坏文件统计。

| 格式和后端 | 路径 | 完全一致 | 双方拒读 | 仅默认可读 | 同时读出但结果不同 |
|---|---:|---:|---:|---:|---:|
| HEIC / FFmpeg | 106 | 88 | 18 | 0 | 0 |
| AVIF / libaom | 251 | 207 | 32 | 12 | 0 |
| AVIF / FFmpeg | 251 | 208 | 32 | 11 | 0 |

对 23 个仅默认可读的组合逐个用原版同名插件[复核可读性](decoder-differences.csv)。涉及 12 条不同路径。11 条触发 AV1 多层或操作点限制，其中 10 条原版两个插件均能交付图像，`quebec_3layer_op2.avif` 两个插件均拒读。另 1 条 `poc_b_506387278.avif` 的静图在两端 libaom 均拒读，FFmpeg 和默认入口都能读，动画轨均通过。原版插件能出图的行记录实际尺寸，拒读行记录错误码及子码，不据此推断所选空间层相同。

## 复跑

需要 Linux、Rust 1.85 或以上、C++20、CMake、pkg-config、Python 3、支持 8/10/12 位的 x265 和以下开发包。另按 [P10 复跑说明](p10-regression.zh-CN.md#复跑)准备公开原件。脚本会校验样本清单，结果只包含元数据和摘要。

```sh
sudo apt-get install -y build-essential cmake pkg-config libaom-dev libdav1d-dev \
    libde265-dev libx265-dev libavcodec-dev libavutil-dev libturbojpeg0-dev libjpeg-dev
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build-backends.sh
python3 benchmarks/sequence/backends.py --public --check
cargo test --workspace --locked --all-features
cargo test --workspace --lib --locked --all-features alternative_single_packet_drain -- --nocapture
```

默认工作目录为 `target/decoder-backends`。省略 `--public` 只跑生成输入。`--check` 要求四张表与记录相同，包括实现名称、版本和摘要。不同平台可省略 `--check` 后复核新表。默认后端的原始样本验证沿用 P10 的独立构建。该批只验功能和兼容性，不更新性能数字。
