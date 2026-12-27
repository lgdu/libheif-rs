# P15.8 浏览器 HEIC 单色与布局兼容

原有 `createHeicReader()` 继续通过 WebCodecs 交给浏览器解码。能力查询通过后，单色流仍可能在出帧时失败。新增可选的 `createHeicStillDecoder()` 在独立 Wasm 模块中使用 **libde265-rs v0.1.2** 解码 HEIC 静图，适合浏览器缺少 HEVC 支持、实际解码失败或输入需要容器级拼装的情形。两条路径独立计数。

## 使用方式

把 [JS 模块](../crates/heif-webcodecs/webcodecs.mjs) 和 `heif_software.wasm` 放在同一目录。在 Worker 内调用，避免阻塞界面。

```js
import { createHeicStillDecoder } from "./webcodecs.mjs";

const decode = await createHeicStillDecoder();
self.onmessage = ({ data }) => {
  const frame = decode(new Uint8Array(data));
  self.postMessage(frame, [frame.data.buffer]);
};
```

可把 Wasm 字节或已编译的 `WebAssembly.Module` 传给工厂。返回的同步解码函数接收完整文件的 `Uint8Array`。每次调用使用独立线性内存，返回独立的 `RGBA` 8 位交错像素，步长 `width * 4`。输入非法、类型不支持或超过预算时捕获 `HeicError`，按 `code` 区分。软件模块需要额外构建，默认桥接包只包含容器读取器。

[软件路径](../crates/heif-webcodecs/src/software.rs)支持 HEVC 单色和 4:2:0、4:2:2、4:4:4，输入位深 8、10、12 位。支持主图、独立 Alpha、Grid、身份派生图、叠加图、裁剪、镜像与旋转。带深度图或多张静图的文件只输出主图。当前输出只用于普通 RGBA8 显示，未实现动画软件解码、增益图合成、ICC 颜色管理或 HDR 色调映射。非方形像素不做额外重采样。

文件上限 256 MiB，画面上限 64 Mi 像素，同时检查 HEVC 参数集中的编码尺寸。每次解码对派生深度、图像与图块访问次数以及累计编码图片和叠加画布像素设限，分别为 16、4096、192 Mi 像素。这些限制无法直接推算进程峰值内存。构建或分发时应保留对应版本的源码、许可与重新构建方式，并核对目标地区的 HEVC 授权要求。

## 回归口径

Linux x86-64，本机运行 Playwright，浏览器取样仅通过本地拦截路由。公开样本的来源、类别和 SHA-256 见[输入清单](../benchmarks/heic-public/samples.csv)。没有把样本或解码像素纳入仓库。

- [容器预检](p15/web-public.csv)覆盖 106 份。47 份静图和 1 份动画进入原生解码。54 份静图在桥接层被拦下，包括 23 份派生布局、19 份方向或像素宽高比、10 份辅助图、2 份裁剪。另有 4 份异格式或损坏对照。
- [原生配置](p15/webcodecs.csv)沿用 9 组输入、3 种浏览器配置、3 种加速偏好。加速偏好不能证明硬件参与。原版浏览器插件的 JavaScript 对照只验证同一浏览器上的静图输出。
- [原生播放](p15/web-playback.csv)只执行预检通过的 48 份。动画在此路径逐帧验证。
- [软件解码](p15/web-software.csv)在默认设置的 Chromium 和 Firefox 分别运行 101 份静图和 4 份对照。用[原版客户端](../benchmarks/heic-public/reference.cc)链接 libheif 1.23.7 和 libde265 1.1.3，以单线程严格模式生成 RGBA8。逐项对照宽高和完整可见像素的 SHA-256，摘要不同时逐字节计算差异数和最大绝对误差。两个浏览器结果必须一致。

## 实测

现有桥接路径的三份 CSV 与 [P14.3](p143-portable.zh-CN.md) 逐字节一致。原生配置中，Chromium 156.0.8078.79 和 Firefox 153.0 默认配置各有 27 组返回不支持。Firefox 打开 `dom.media.webcodecs.h265.enabled` 后 27 组全部出帧，每种加速偏好各 56 帧。5 组优先硬件的静图输出与原版浏览器插件 JavaScript 逐字节一致。

原生公开样本中，Firefox 开启 H.265 后 39 份静图与原版浏览器插件逐字节相同，1 份动画输出 24 帧。其余 8 份单色静图虽然通过能力查询，实际解码均失败，原版浏览器插件也均返回 `EncodingError`。结合预检阶段拦下的 54 份布局，软件路径需要额外覆盖 62 份静图。

软件解码器在两个浏览器中都补齐了这 62 份静图。全部 101 份 HEIC 静图的宽高和 RGBA8 摘要均与原版一致，包括 8064 × 6048 的 Grid。两个浏览器共 202 条像素对照，最大绝对误差为 0。4 份反例在两个浏览器中均被拒绝。原生解码失败与软件解码通过分别保留在两张表中。

| 软件解码范围 | Chromium 156.0.8078.79 | Firefox 153.0 |
|---|---:|---:|
| 原生已出帧，像素一致 | 39/39 | 39/39 |
| 单色原生出帧失败，软件像素一致 | 8/8 | 8/8 |
| 原生预检不支持的布局，软件像素一致 | 54/54 | 54/54 |
| 拒绝异格式或损坏输入 | 4/4 | 4/4 |

上表按 Firefox 开启 H.265 后的原生结果分组。两列均使用默认浏览器设置下的软件解码器。单独验证的 24 帧动画不计入静图对照。

Rust 测试 10 项全部通过，包括实际加载容器 Wasm 的桥接测试。Node.js 24.22.3 的 17 项测试全部通过，含可选解码器的输入验证和跨调用像素所有权。Node.js 复核 105 份输入的状态、尺寸和像素摘要也均与两种浏览器一致。可用 `--node-only` 重跑，此模式无需安装浏览器或运行原生解码器。

## 独立软件模块的构建

在 Linux x86-64 上用 Rust 1.85.0 编译到 `wasm32-unknown-unknown`。[构建脚本](../benchmarks/sequence/build-web-software.sh)校验上游源包，按依赖顺序直接编译四个库和适配器。固定 crate 名称和相对路径，保留溢出检查，移除发布文件中的符号和临时目录名。核心 crate 继续由正常 Cargo 工作区构建。

本次分别从工作树和单独解压的源码目录构建。两个模块逐字节相同，大小均为 771,134 字节，SHA-256 为 `bf7a6ad5d1a89e3c8231d012fc3910e0b934941d57bd5d904a054ce7a74e0581`。其他编译器或工具链版本可能产生不同的二进制。

## 本地复现

按 [WebCodecs 说明](webcodecs.zh-CN.md#复现)准备上游源码与原生依赖、公开样本、9 组配置和浏览器。使用 [v0.1.2 正式发布包](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)提供的 `libde265-rs-0.1.2-source.tar.gz`。脚本校验与同版原生 SDK 的 `BUILD.txt` 相同的 SHA-256，离线构建独立模块。GitHub 自动生成的源码压缩包打包方式不同，不能用于此校验。

```sh
export RUSTUP_TOOLCHAIN=1.85.0
rustup target add wasm32-unknown-unknown
mkdir -p target
export WEB_WORK="$PWD/target/webcodecs"
export DE265_RS_SOURCE_ARCHIVE="$PWD/target/libde265-rs-0.1.2-source.tar.gz"
curl --fail --location --proto '=https' --proto-redir '=https' \
  https://github.com/lgdu/libde265-rs/releases/download/v0.1.2/libde265-rs-0.1.2-source.tar.gz \
  -o "$DE265_RS_SOURCE_ARCHIVE"
bash benchmarks/sequence/build-webcodecs.sh
bash benchmarks/sequence/build-web-software.sh
export HEIC_WASM="$WEB_WORK/heif_webcodecs.wasm"
export HEIC_SOFTWARE_WASM="$WEB_WORK/heif_software.wasm"
export HEIC_SOFTWARE_FIXTURE="$PWD/target/libheif-bench/libheif-1.23.7/tests/data/clap_cropped.heic"
cargo test --locked -p heif-webcodecs -- --include-ignored
node --test crates/heif-webcodecs/webcodecs.test.mjs
python3 benchmarks/sequence/web_public.py
python3 benchmarks/sequence/webcodecs.py --chromium /usr/bin/chromium --public
python3 benchmarks/sequence/web_software.py --chromium /usr/bin/chromium --check
python3 benchmarks/sequence/web_software.py --node-only
for name in web-public web-playback webcodecs; do
  cmp "$WEB_WORK/$name.csv" "docs/p15/$name.csv"
done
```

`--check` 和 `cmp` 包括浏览器版本。其他环境应先比较解码状态、帧数和像素列。上述试验仅覆盖当前平台、这些公开文件和合成输入，尚未验证其他系统的浏览器或硬件解码器。
