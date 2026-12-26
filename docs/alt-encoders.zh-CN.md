# P11.7　AVIF 与 HEIC 可选编码器

[P11.12](backend-parameters.zh-CN.md) 对齐 rav1e 4:2:0 → 4:2:2 的默认路径和仅首选算法。两种路径分别对照主项码流与解码平面。

在 Linux x86-64 上将 Rust 和 libheif 1.23.7 分别链接到同一批原生库，独立生成 61 对文件。**同一份文件由双方解码，122 份全部一致**。分别编码同一份输入时，50 对主图的重建像素相同，46 对主图压缩数据也相同。其余 11 对主图重建差异都出现在 SVT 动画中。编码专项另测耗时和内存。

## 如何选择

| 格式与 Cargo 功能 | 本轮依赖 | 范围与限制 |
|---|---|---|
| `heif-avif/rav1e` | rav1e 0.7.1 | 8/10/12 位灰度、4:2:0、4:2:2、4:4:4。动画每边至少 16，支持单色 Alpha。无损须另选 libaom |
| `heif-avif/svt` | SVT-AV1 2.3.0 | 8/10 位 4:2:0。静图向右、向下补齐并写 `clap`。动画宽高均为偶数且至少 64。Alpha 使用独立单色编码器 |
| `heif-heic/kvazaar` | Kvazaar 2.3.2，8 位构建 | 灰度与 4:2:0，支持无损。静图可补齐，动画宽高须为 8 的倍数。进程内只允许一个活动实例，动画辅助轨可选 x265。暂不支持 B 帧或开放 GOP |

三个功能各自启用 `encode`，保留 libaom 或 x265 依赖。原有接口、默认后端和默认质量保持不变。显式选择未编译的库返回 `BackendUnavailable`，原生库打开或提交失败返回 `BackendFailed`。不会静默替换编码器。`available()` 和 `version()` 检查本构建的链接情况，不能保证任意输入均可编码。

```rust
use heif_avif::{EncodeError, EncodeMode, EncoderBackend, PlanarImage,
                SequenceEncoder, encode_planar_with_backend};

// Cargo 功能 heif-avif/svt。输入为全范围 1/13/6 的 I420 或 I420p10。
fn still(image: &PlanarImage) -> Result<Vec<u8>, EncodeError> {
    encode_planar_with_backend(image, EncodeMode::Lossy(70), 1,
                               EncoderBackend::Svt.into())
}

fn movie() -> Result<SequenceEncoder, EncodeError> {
    let mut enc = SequenceEncoder::new(Default::default())?;
    enc.set_backends(EncoderBackend::Svt.into(), EncoderBackend::Aom.into())?;
    Ok(enc)
}
```

透明静图用 `encode_planar_with_alpha_backends` 指定颜色和单色 Alpha 两个后端，`AlphaOptions` 分别设定质量。主辅图允许不同位深和右侧、底部不同的填充量，两个可见区域都须从左上角起且尺寸一致。动画在首帧前调用 `set_backends`，第二个选择同时作用于 Alpha 和深度轨。深度轨始终要求无损。封面沿用原接口，可先独立编码再传给 `set_encoded_cover`。

当前仅覆盖原生平面静图与 `SequenceEncoder`，未为 RGB、Grid、增益图等高层写入入口分别增加选择开关。尚未对齐动态插件、所有配置参数和所有 GOP 策略。

## 互读与质量

[逐文件结果](alt-interop.csv)记录 58 份静图和 64 份动画，含 44 份透明文件。合成图为 128×128，另测 61×45 奇数静图。每份动画的五帧时长为 100、250、400、33、71 毫秒，播放两轮。Rust 与原版分别用 dav1d 及 libde265 读取相应格式，核对可见尺寸、采样、位深、时长、原生 YUV 和独立 Alpha。共 698 帧，Rust 另以逆序定位每一帧，按帧号和末尾时间戳共跳转 1,280 次。解码器相同，这组结果主要验证容器、时序和编码器接入。

- Rust 从 AV1 实际序列头构造 `av1C`，HEVC 由 VPS/SPS/PPS 构造 `hvcC`。表中保留配置长度、前 23 字节以内的配置数据及主辅同步点。核对每隔 1、2、3 帧的 Rust 同步点及实际跳转结果。
- libheif 的 rav1e 与 SVT 插件可能把单色 Alpha 扩成 4:2:0。仅对已明确标为 Alpha 的 AV1 辅助图或轨读取 Y，保留位深与范围，仍校验码流与配置。深度轨、无类型和旧式轨道的识别条件保持不变。
- Rust 透明文件中，rav1e 使用独立 rav1e，SVT 配 libaom，Kvazaar 静图两次打开同一后端，动画配 x265。原版把同一插件用于主辅。22 对透明配置中 4 对 Alpha 重建相同。每份文件的两种读法均一致。

[编码比较](alt-encoding.csv)以完整文件计算字节差，以首轮主图全部原生分量等权计算 PSNR，峰值为对应位深的最大码值。Alpha 单独计量，重复播放不增加权重。`same_payload` 只比较主图压缩内容，排除配置记录、辅助数据和容器。下表是 8 位 4:2:0、质量 70、无透明的代表结果。动画请求全帧独立编码。

| 后端 | 类型 | Rust 字节 | 原版字节 | 大小变化 | Rust PSNR | 原版 PSNR |
|---|---|---:|---:|---:|---:|---:|
| rav1e | 静图 | 15,196 | 15,176 | +0.13% | 38.51 | 38.51 |
| rav1e | 动画 | 75,419 | 75,400 | +0.03% | 38.57 | 38.57 |
| SVT-AV1 | 静图 | 19,367 | 19,347 | +0.10% | 45.06 | 45.06 |
| SVT-AV1 | 动画 | 119,873 | 103,745 | +15.55% | 49.92 | 46.64 |
| Kvazaar | 静图 | 21,772 | 21,754 | +0.08% | 49.67 | 49.67 |
| Kvazaar | 动画 | 97,296 | 97,280 | +0.02% | 47.00 | 47.00 |

### SVT 的两项取舍

**全帧独立播放**　原版 SVT 在请求全帧独立时只把第 0 帧标成同步点。Rust 在 2.3.0 逐帧请求关键帧，五帧都可独立起播。8 位示例文件增加 15.55%，10 位增加 18.50%。这两项有实际随机访问能力差别。

**10 位低延迟帧间编码**　2.3.0 在速度预设 12 下出现明显误差。质量 70、关键帧间隔 2 的五帧样本中，Rust 显式用 12 时为 30.8792 dB，改用 10 时为 40.1383 dB。原版显式用 10 时为 40.1479 dB。Rust 因此仅为 SVT 2.x 的这个模式将默认预设降到 10，文件 58,613 字节，相对原版默认 58,835 字节小 0.38%，增加 9.26 dB。显式预设优先。4.3.x 对应默认值为 7，仅用 4.3.0 做了独立原生探针，未计入互读表。这些合成结果不能外推到手机照片或其他版本。

### 参数与无损请求

[运行时参数](alt-parameters.csv)列出原版实际注册的 17 个参数。对照工具将未指定质量与显式质量分别编码，逐字节比较。rav1e 未注册质量默认值，本构建实际等效于 0，SVT 和 Kvazaar 等效于 50。此处模拟的是原版插件默认值，Rust 应用仍显式传入 `EncodeMode`。`EncoderChoice.speed` 只供 rav1e 和 SVT 使用，线程预算为 1–16。表中速度 −1 表示未指定，Kvazaar 的线程字段 0 表示原版无对应参数，Rust 使用 1。[P11.11](backend-parameters.zh-CN.md) 新增独立参数入口、分块、量化上下限、QP 与调优。SVT 4.3.0 另验证无损，2.3.0 保持原限制。

[无损检查](alt-lossless.csv)单列 12 次请求。Kvazaar 双向还原输入，最大误差为 0。原版 rav1e 和 SVT 2.3.0 虽能接受通用无损设置，静图最大误差分别为 216 和 2，动画为 221 和 2。Rust 严格接口拒绝这两种请求，避免生成被误认作无损的文件。

[扩展构建](alt-upstream.csv)执行原版四项测试，10 个 JUnit 节点共 510 条断言。变尺寸测试枚举已装插件，混合位深与空选项测试使用上游默认选择。Rust 验证 Kvazaar 单色回归，以及三后端在 128×64 首帧后拒绝三种尺寸变更并继续接收正确帧。原版 SVT 在变尺寸测试退出时记录未发送 EOS 的警告，测试通过。Rust 在 2.3.0 显式排空。

## 既有样本

沿用 [106 份公开 HEIC](heic-public.csv) 和 [251 份官方 AVIF](avif-official.csv) 的回归基线，核对 13 张表共 1,918 行，包括主图、透明、动画、重排与随机跳转。保留原有拒读与单侧可读分类。公开样本只做解码回归，不计入以上合成图的编码质量与文件大小对比。

## 复现

小端 Linux x86-64，安装 Rust 1.85 以上、Python 3、CMake、C++17、pkg-config、dpkg-deb 和[基准依赖](../benchmarks/libheif/build.sh)，另需开发库 libavcodec、libavutil、dav1d、libaom、libde265、x265。[依赖脚本](../benchmarks/sequence/build-alt-deps.sh)校验 Debian 二进制包与 Kvazaar 源码的 SHA-256，提取到本地目录。[原版构建](../benchmarks/sequence/build-alt.sh)使用独立目录，保持现有解码基线不变。

```bash
bash benchmarks/sequence/build-alt-deps.sh
bash benchmarks/sequence/build-alt.sh
deps="$PWD/target/alt-encoders/deps"
export PKG_CONFIG_PATH="$deps/lib/pkgconfig:$deps/usr/lib/x86_64-linux-gnu/pkgconfig:$PKG_CONFIG_PATH"
export LD_LIBRARY_PATH="$deps/lib:$deps/usr/lib/x86_64-linux-gnu:$LD_LIBRARY_PATH"
python3 benchmarks/sequence/alt.py --check
cargo test --locked -p heif-avif --features rav1e,svt
cargo test --locked -p heif-heic --features kvazaar
```

修改 `ALT_WORK` 时将同一路径传给 `--work` 并修改 `deps`。`--check` 逐字节复核五张 CSV，压缩字节可能受原生库版本、CPU 和构建参数影响。运行仅生成临时合成图。分发需核对 [rav1e](https://github.com/xiph/rav1e/tree/v0.7.1)、[SVT-AV1](https://gitlab.com/AOMediaCodec/SVT-AV1/-/tree/v2.3.0)、[Kvazaar](https://github.com/ultravideo/kvazaar/tree/v2.3.2) 及实际链接库的许可，并单独评估 HEVC 专利授权。
