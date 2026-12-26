# P11.11–12 后端配置与参数对照

基线为 libheif 1.23.7。按[配置表](compatibility/config.csv)的 P11 行计，**68 项中已实现并验证 49 项，部分实现 18 项，另 1 项上游停用**。这里核验 Rust 的配置语义，C 结构体布局、符号和插件 ABI 留给 P12。

原来的 17 个未实现项中，15 项已验证，1 项部分实现，1 项上游停用。

| 原缺项 | 对照结果 |
|---|---|
| `heif_unci_image_parameters.version` | 默认 1。源和目标的较小版本为 1 时复制字段，目标版本保持不变。 |
| rav1e 的 `tile-rows`、`tile-cols`、`min-q` | 行列默认 4，接受 1 到 64 的二次幂，1 表示不传该选项。量化下限为 0–255。 |
| SVT 的 `tile-rows`、`tile-cols`、`qp`、`min-q`、`max-q`、`tune`、`lossless` | 行列传入 log₂。显式 QP 覆盖质量，读取未设置的 QP 返回不支持。2.3.0 未注册无损，4.3.0 验证无损及新增调优值。 |
| VVenC 和 uvg266 各自的 `lossless` | 显式兼容入口复现原版，返回请求的实际处理方式。两者都没有可靠的无损能力。 |
| x264 的 `tu-intra-depth` 和 `complexity` | 前者只存储。后者初值 0，无声明默认值，达到 60 后尝试设置两个原生选项。本机 59、60、100 的切片无变化。 |
| `x264:*` | 部分实现。按调用次序交给 x264，原生值错误在编码时返回。只接受可信配置，固定长度前缀、尺寸及借用平面布局。限制裁剪、隔行、文件访问和 OpenCL。 |
| SVT 的 `chroma` | 上游 `#if 0`。两个版本都未注册，双方拒绝 420 和 444，不计为可用选项。 |

## 如何使用

兼容参数对象从插件默认值开始。原有接口保留应用显式指定的速度、线程和质量策略。参数通过 `get` 和 `set` 读写。通用整数接受十进制前缀，无数字按 0，超出 i32 的输入由 Rust 拒绝。布尔值仅 `true` 和 `1` 表示真。设置、回读、交给后端及最终像素分开验证。

`heif-avif` 启用 `svt` 后，静图可以这样配置。动画使用 `SequenceEncoder::set_picture_parameters` 在首帧前固定参数。

```rust
use heif_avif::{Av1EncoderParameters, EncoderBackend, PlanarImage};

fn encode(image: &PlanarImage) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut p = Av1EncoderParameters::new(EncoderBackend::Svt)?;
    p.set("tile-rows", "1")?;
    p.set("tile-cols", "2")?;
    p.set("threads", "1")?;
    p.set("qp", "19")?;
    p.set("tune", "psnr")?;
    Ok(p.encode_planar(image)?)
}
```

| 入口 | 要点 |
|---|---|
| `Av1EncoderParameters` | 可枚举名称、检查默认值和查询 `supports_lossless()`。rav1e 无已注册的 quality，专用设置器初值 0。SVT 质量默认 50。 |
| `X264Parameters` | 默认 `slow`、`ssim`、420。`lossless=true` 单独设置后仍可能有损，实测 `x264:qp=0` 可逐像素还原。 |
| `J2kParameters::openjpeg()` 和 `openjph()` | OpenJPEG 色度初值为 `undefined`。OpenJPH 核对变换、级数、顺序、图块、码块和注释。`openjph_with_tile_parts()` 另选启用条件宏时的行为。 |
| `heif_vvc::EncoderOptions` | `encode_planar_with_libheif_parameters` 和 `SequenceEncoder::new_with_libheif_parameters` 返回 `LosslessEffect`。严格入口继续拒绝不可靠的无损请求。 |
| `JpegParameters` 和 `KvazaarParameters` | 默认 50，范围 0–100。Kvazaar 的无损标志独立，关闭后恢复先前的质量。 |
| `UnciParameters` 和 `UnciEncodingOptions` | 默认 v1 和 v8。`encode` 采用输入尺寸和嵌套压缩方法。`add_empty` 优先直接参数，要求非零且整除画布的完整图块。 |

## P11.12 改动

### 编码前色度转换

`Av1EncoderParameters`、`J2kParameters` 和 `X264Parameters` 提供 `only_use_preferred_chroma_algorithm()` 和 `set_only_use_preferred_chroma_algorithm(bool)`。默认 `false`，对支持的 4:2:0 ↔ 4:2:2 转换复现 libheif 的 RGB 往返、裁限与舍入。按色度块计算，省去整张 RGB 中间图。此路径可能改变亮度。如果应用希望保持原始 Y 平面，设为 `true`，使用双线性上采样和平均下采样。独立的 `PlanarImage::convert_chroma` 继续使用保持 Y 的策略。解码路径不变。

| 固定输入与主项大小 | 默认，原版与 Rust 相同 | 仅首选算法，原版与 Rust 相同 |
|---|---:|---:|
| rav1e 4:2:0 → 4:2:2 | 32,901 字节 | 29,090 字节 |
| OpenJPEG 4:2:2 → 4:2:0 | 17,601 字节 | 16,033 字节 |

[338 组色度对照](encoder-chroma.csv)用可逆 OpenJPEG 比较主项码流和解码平面，并用原版解码 Rust 文件。覆盖 64×40 和 65×35、两个转换方向、8/10/12 位、矩阵 1/2/4/5/6/7/9、全幅与限幅、两种策略。另有两组 12 位舍入边界，用于区分未指定矩阵 2 的输入系数与 BT.601。对这组输入，输出矩阵采用 BT.601，第一步仍需按原始矩阵取系数。

- 170 组默认路径和 126 组仅首选路径的主项码流与解码平面逐字节一致。
- 另 42 组是 65×35 仅首选的 4:2:0 → 4:2:2。[原版末列循环](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/color-conversion/chroma_sampling.cc#L383-L393)只写到倒数第二行。Rust 补全最后一个 Cb 和 Cr。[独立校验](../benchmarks/sequence/encoder_chroma.py)按 9∶3∶3∶1 加权并舍入这两个样值，逐字节比较其余平面。表中保留真实差异，标为 `corner-checked`，不计作相同。168 组首选路径均保留 Y。

### 参数调用顺序与布局

- [x264 的 56 组](x264-parameters.csv)覆盖重复设置、别名、覆盖顺序、重置、编码期报错、裁剪以及独立序列头。39 组静图和 3 组三帧动画的 VCL 切片一致，12 组双方拒绝。`x264:interlaced=1` 与 `x264:fake-interlaced=1` 在原版可输出，Rust 仅支持逐行。透传仍为部分实现。序列禁用重复头时从编码器单独取得 SPS/PPS。借用平面按最终布局检查长度。
- 非压缩编码器的 `UnciEncodingOptions::STRING_PARAMETERS` 列出 `interleave`，默认 `planar`，`valid_string_values` 返回 `Ok(None)`。`get_parameter` 与 `set_parameter` 均返回不支持。7 个值和 4 个未知键共 11 组双边结果一致。实际交错用 `Layout.interleave` 指定，失败的通用写入不会改变布局。

### 构建配置

[17 个开关](backend-switches.csv)在七套原版构建中核对 119 个缓存值与链接对象，并按格式枚举实际描述符。16 项至少启用过一次。八项默认值一致。x264 与 libaom 解码器在原版默认开、Rust 默认关。JPEG 和 OpenJPEG 有四项按读写方向合并启用，FFmpeg 分包选择，非压缩布局内建，WebCodecs 为独立包。本轮保持 Cargo 默认值。

[四种配置的 88 条观测](backend-builds.csv)把 FFmpeg 拆成六个包，每种配置 22 条。分别看配置计划、已安装的库和运行时能力。

| 场景 | 原版 CMake 计划启用（共 17 项） | Rust 验证范围 |
|---|---:|---|
| 最小 | 0 | 关闭默认特性，另用 9 项 API 测试检查未启用后端时的选择与拒绝 |
| 默认 | 3 | 按包核对 Cargo 默认特性、依赖及原生适配器 |
| 显式开启 | 17 | 10 个解码器可查询信息，10 个方向通过符号解析与装载，另有 1 个内建和 1 个 Wasm 检查 |
| 缺少开发包 | 2 | 隐藏对应 pkg-config 元数据，20 个外部依赖方向按预期拒绝，内建和 WebCodecs 不适用 |

四次新 CMake 配置只检查链接计划。缺少 13 个外部依赖时原版跳过相关后端，Cargo 显式选择时构建报错。去重后运行 50 组 Cargo 检查，32 组成功，18 组符合缺包预期。另逐方向移除链接库，核对 20 组链接失败。`heif-sequence` 检查特性转发。WebCodecs 本轮只检查 Wasm，实机结果见[浏览器验证](webcodecs.zh-CN.md)。动态插件与跨平台加载留给 P12。17 个构建开关均保留部分实现。

## 与原版逐项对照

| 构建 | 注册描述 | 双方读写一致 |
|---|---:|---:|
| [10 个插件，SVT 2.3.0](backend-parameters.csv) | 38 | [306](backend-values.csv) |
| [SVT 4.3.0](svt4-parameters.csv) | 10 | [88](svt4-values.csv) |
| [OpenJPH 0.21.2 补充构建](openjph-extended-parameters.csv) | 9 | [51](openjph-extended-values.csv) |

共 445 次双边读写，逐次核对是否有默认值、写前值、返回类别和写后值。每组首行 `reset=1` 会新建编码器。上表三套构建存在重复名称，不能相加作为功能数。

- [AV1 实编码](av1-encoded-parameters.csv) 23 组主项码流和解码像素完全一致。SVT 4.3 无损请求还原源像素，2.3 和 rav1e 的专用无损标志仍有损。
- [JPEG 2000 与 HTJ2K](../crates/heif-j2k/tests/parameters.rs) 28 组主项码流和解码像素一致。
- 当前 OpenJPH 头文件的版本宏拼写与插件条件不同。默认构建可读写注释但不额外发出 COM，未注册 TLM 和 tile-part 划分。独立补充构建显式定义插件识别的版本宏。[16 组码流](openjph-tile-parts.csv)逐字节相同。CPRL 下原生库忽略按分辨率拆分，测试按标记长度和 Psot 计数。
- [VVC](../crates/heif-vvc/tests/parameters.rs) 对照 10 组原生码流，均相同。两种解码器合计 18 组像素一致、2 组均拒读。VVenC 忽略无损请求，最大误差 49。uvg266 0.8.1 传入无损选项后，VVdeC 和 FFmpeg 都拒读。参数验证只说明行为一致。
- [非压缩参数](unci-copy.csv) 27 组默认值与版本复制一致，[文件互读](unci-options.csv) 20 组像素一致、3 组双方拒绝。模式 0 为整图，1 为嵌套，2 为直接参数覆盖嵌套，3 为缺参数，4 为不能整除，5 为仅传直接参数。压缩 0/3/4/5 分别为关闭、DEFLATE、zlib、Brotli。v7 开始复制简式偏好，但本版实际仍按布局选头。可用 `Image::encode_with_short_form` 显式控制。
- JPEG 和 Kvazaar 本轮复核参数，编码证据沿用 [JPEG 互读](jpeg-interop.csv)和[替代编码器互读](alt-interop.csv)。

## 复跑

使用 Linux 和与各批文档一致的依赖，先执行 `benchmarks/sequence` 下的 `build-backends.sh`、`build-jpeg.sh`、`build-j2k.sh`、`build-avc.sh`、`build-vvc.sh`、`build-alt.sh` 和 `build-uncompressed.sh`。沿用各脚本的 `*_WORK`、原生库搜索路径和 pkg-config 环境。

```sh
export PARAMETER_WORK=target/parameters
bash benchmarks/sequence/test-backend-parameters.sh
python3 benchmarks/sequence/encoder_chroma.py --work "$PARAMETER_WORK" --check
bash benchmarks/sequence/test-backend-minimal.sh
python3 benchmarks/sequence/backend_builds.py --check
```

构建审计另需 `wasm32-unknown-unknown` 目标，并设置七套构建共用的 `CMAKE_PREFIX_PATH`、`PKG_CONFIG_PATH` 与 `LD_LIBRARY_PATH`。

默认比较 2.3.0。验证 4.3.0 时在独立前缀用对应头文件和库重建原版 SVT 插件及 `parameter-worker`，将该工作器和 `parameters-reference` 放到 `$PARAMETER_WORK/sv4`。`SVT4_LIBRARY_PATH` 指向原版库及 SVT 4.x，跨运行库时可另设 `SVT4_LOADER`。使用 `python3 benchmarks/sequence/parameters.py --work "$PARAMETER_WORK" --svt4 --check`，再使用独立的 `CARGO_TARGET_DIR`，在同一 4.3.0 编译环境运行 `bash benchmarks/sequence/test-av1-parameters.sh --svt4`。

OpenJPH 补充验证另建目录，使用相同源文件和 0.21.2 库，只在编译 `encoder_openjph.cc` 时加 `-DOPENJPH_MAJOR_VERSION=0 -DOPENJPH_MINOR_VERSION=21`，重链独立 libheif 与 `j2k-reference`。设置 `OPENJPH_EXTENDED_LIB` 为其共享库目录，`J2K_EXTENDED_REFERENCE` 为对应的可执行文件路径，再运行上述脚本。补充构建和默认构建分别校验。
