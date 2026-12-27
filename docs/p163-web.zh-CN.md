# P16.3　浏览器 HEIC 动画、SDR 色彩和大图预算

[软件解码源码](../crates/heif-webcodecs/src/software.rs) · [调用接口](../crates/heif-webcodecs/webcodecs.mjs) · [逐帧记录](p16/web-display.csv) · [静图基线](p158-web.zh-CN.md)

独立模块使用 libde265-rs v0.1.2，可以在浏览器不支持 HEVC 时解码静图和动画。P16 的 `heif_software.wasm` 从 JavaScript 导入内存，请同时更新同一包内的 `webcodecs.mjs`。原有 `createHeicReader()` 继续交给浏览器 WebCodecs 解码。

## 在 Worker 中使用

```js
import { createHeicAnimationDecoder, createHeicStillDecoder } from "./webcodecs.mjs";

const response = await fetch(new URL("./heif_software.wasm", import.meta.url));
if (!response.ok) throw new Error("无法加载 HEIC 模块");
const module = await WebAssembly.compile(await response.arrayBuffer());
const animation = await createHeicAnimationDecoder(module);
const still = await createHeicStillDecoder(module);
const options = {
  maxMemoryBytes: 256 * 1024 ** 2,
  maxOutputBytes: 32 * 1024 ** 2,
  colorSpace: "srgb",
};

self.onmessage = async ({ data }) => {
  const input = new Uint8Array(data.bytes);
  const send = frame => self.postMessage(frame, [frame.data.buffer]);
  try {
    if (data.movie) {
      await animation(input, { ...options, onFrame: send });
    } else {
      send(still(input, options));
    }
    self.postMessage({ done: true });
  } catch (error) {
    self.postMessage({ error: error.code ?? error.message });
  }
};
```

接收端可用 `new ImageData(new Uint8ClampedArray(frame.data.buffer), frame.width, frame.height)` 绘制 sRGB 帧。示例直接发送所有帧。长动画建议让 `onFrame` 返回 Promise，接收端绘制完再确认，以免传输队列积压。[实际测试](../benchmarks/sequence/web_application.mjs)每次只传一帧并等待 Canvas 回读。每个帧对象独立拥有 RGBA8 数据，行跨度为宽度的四倍。

### 动画播放

- `await animation(bytes, {onFrame, signal})` 返回帧数。`onFrame(frame, index)` 从 0 开始，按显示顺序逐帧调用。帧的 `timestamp` 和 `duration` 以微秒计，时间区间共用舍入后的端点。解码器不主动延时，应用按时间戳控制播放。
- [软件动画](../crates/heif-webcodecs/src/software/movie.rs)沿用 [WebCodecs 轨道检查](../crates/heif-webcodecs/src/plan.rs)。每次读取一个连续播放轮次，保留 HEVC 参考帧，按实际图片标签核对重排顺序，样本描述变化前排空旧解码器。取消在下一次取帧前生效，无法中断一次同步解码。回调抛错直接传回调用者。
- 支持单个启用的、不带辅助轨的 HEVC 主序列。透明及深度轨、重复或反向编辑、跨剪辑跳转、仅解码不显示的样本和不连续时间线仍受限。输入文件整份保留，索引最多 100,000 帧、16 MiB，逐帧释放已复制出的软件 RGBA 缓冲。

### 色彩范围

`colorSpace: "source"` 是默认选项，保留原有 YUV 转 RGBA8 的结果。指定 `"srgb"` 会在该结果上执行 [SDR 转换](../crates/heif-webcodecs/src/software/color.rs)，保持 Alpha 字节不变。

- 优先读取主图或当前轨道描述的 `prof`、`rICC`。支持 ICC v2、v4 的 RGB 矩阵与曲线配置，使用 D50 PCS 色度适配、`curv` 表或单一伽马、`para` 类型 0 至 4。未实现 LUT 配置和每层独立 ICC 合成。
- 没有 ICC 时使用 NCLX 或码流颜色信号。支持 BT.709、BT.2020、Display P3 原色，SDR 传递函数编号 1、4、5、6、8、13、14、15。对缺失或不支持的信号、预乘静图、PQ 和 HLG 返回错误。输出限于转换后的 8 位 SDR，未引入 HDR 色调映射或增益图合成。

### 内存

`maxMemoryBytes` 限制单次调用的 Wasm 线性内存，允许 4 MiB 至 2 GiB，按 64 KiB 页向下取整，默认 1 GiB。初始 4 MiB，按需增长。`frame.memoryBytes` 记录交付该帧时的线性内存长度。它包含输入的内部副本、索引、解码器和像素缓冲，不涵盖 JS 输入、帧副本、消息队列、浏览器及 Canvas。请同时限制 Worker 数量。

`maxOutputBytes` 单独限制每帧可见输出字节，默认及最大值均为 256 MiB。在送入 HEVC 解码器前按容器尺寸核对，编码尺寸另受 64 Mi 像素上限约束。预检查和可报告的预留失败产生 `HeicError` 的 `limit`，Wasm 运行时陷阱按 `decode` 处理。内存预算过小也可能触发陷阱。

## 验证结果

本次独立模块使用 [源码 089a7ed](https://github.com/lgdu/libheif-rs/tree/089a7eddda47e7c93a4348875a7a920740ce3547) 和 Rust 1.85.0，大小为 979,887 字节，SHA-256 为 `dbd9cccd3f9db53b349303f6e777d0b6be398a916a807830ebab4e5550ea8919`。

从开发包中的两个源码归档重建，Wasm 和 JavaScript 均与实测文件逐字节一致。开发包包含源文件、许可证、使用说明及离线重建命令，未包含测试图。

宿主 Rust 测试 14 项通过，包含 4 项颜色测试和真实 Wasm 桥接。Node.js 的 20 项测试均通过，覆盖预算、回调、取消、缓冲区所有权和 24 帧排空。原有容器桥接的 106 份预检与 P15 完全相同，48 份符合原生解码的容器预检条件，其余 58 份在容器检查阶段被拒绝。本轮没有重新衡量浏览器原生 HEVC 播放。

软件静图按 [P15.8](p158-web.zh-CN.md) 的同一批输入复核。Node.js、Chromium、Firefox 的结果均与基线一致，两个浏览器的结果表与 [P15 软件静图表](p15/web-software.csv)逐字节相同，101 份有效文件的尺寸和 RGBA8 像素全部相同，另外 4 份双方拒读。

### 动画与显示

Linux x86-64 下的 Node.js 24.22.3、Chromium 156.0.8078.79、Firefox 153.0 在 19 组输入和选项组合上得到相同结果，详见[逐帧记录](p16/web-display.csv)。每个运行时分别统计 109 次输出和 4 次预期拒绝。

公开样本 24 帧，另有变帧率、8 位 B 帧、10 位 B 帧各 9 帧，共 51 个不同的动画帧。源色与 sRGB 各测一轮，每个运行时核对 102 帧。用[原版客户端](../benchmarks/sequence/web_animation.cc)链接 libheif 1.23.7 和 libde265 1.1.3，按每帧时长计算起止微秒，再对照夹具时序与像素。全部时间戳、时长和可见 RGBA8 摘要一致。两种浏览器的 Worker 将每帧传回页面，经过 Canvas 绘制与回读后的字节也完全一致。

三张公开 ICC 图先由原版 libheif 解码到 RGBA8，再用 LittleCMS 2.19 做相对比色转换。另用合成封面仅改变 NCLX 原色编号，由 NumPy 根据原色色度坐标与 D65 独立计算参考值。两组均逐字节检查，Alpha 完全一致。

| 输入 | 差异字节 | 最大绝对误差（8 位） |
|---|---:|---:|
| `icc-rainbow-451x461` | 0 | 0 |
| `icc-with-alpha-512x512` | 0 | 0 |
| `icc-display-p3-10bit` | 17,567 | 1 |
| `nclx-1` | 0 | 0 |
| `nclx-9` | 26 | 1 |
| `nclx-12` | 15 | 1 |

### 48 MP 实测

公开的 8064 × 6048 Grid 每帧输出 195,084,288 字节。在 128 MiB 线性内存预算下返回 `limit`。改为 256 MiB、将单帧输出预算设为恰好少一字节时也返回 `limit`。恢复到完整帧字节数后都能解码，交付时的线性内存为 207,618,048 字节，像素摘要与原版一致。该数字只衡量 Wasm 线性内存。

首次并发构建时，Firefox 的 48 MP Worker 验证超过原脚本 180 秒的等待窗口。复测将验证器等待时间延长到 600 秒，保留相同的输入、解码预算与像素校验。此轮用于验证正确性和预算，未将完成时间作为性能指标。

## 复验

按 [P15.8](p158-web.zh-CN.md) 准备 Rust 1.85.0、libde265-rs v0.1.2 正式源包、libheif 1.23.7 原生前缀、公开 HEIC 缓存、WebCodecs 夹具和两个浏览器。另需 Pillow、LittleCMS 和 NumPy。以下命令假定 `PREFIX` 指向原版安装目录，`DE265_RS_SOURCE_ARCHIVE` 指向已校验的源包。

```sh
export RUSTUP_TOOLCHAIN=1.85.0 WEB_WORK="$PWD/target/webcodecs"
bash benchmarks/sequence/build-webcodecs.sh
bash benchmarks/sequence/build-web-software.sh
export HEIC_WASM="$WEB_WORK/heif_webcodecs.wasm"
export HEIC_SOFTWARE_WASM="$WEB_WORK/heif_software.wasm"
export HEIC_SOFTWARE_FIXTURE="$PWD/target/libheif-bench/libheif-1.23.7/tests/data/clap_cropped.heic"
export HEIC_SOFTWARE_ANIMATION="$WEB_WORK/fixtures/sequence24.heic"
cargo test --locked -p heif-webcodecs -- --include-ignored
node --test crates/heif-webcodecs/webcodecs.test.mjs
c++ -std=c++17 -I"$PREFIX/include" benchmarks/sequence/web_animation.cc \
  -L"$PREFIX/lib" -Wl,-rpath,"$PREFIX/lib" -lheif -o "$WEB_WORK/web_animation"
python3 benchmarks/sequence/web_display.py --chromium /usr/bin/chromium --check
python3 benchmarks/sequence/web_software.py --chromium /usr/bin/chromium --check
python3 benchmarks/sequence/web_software.py --node-only
```

[验收程序](../benchmarks/sequence/web_display.py)记录浏览器、Node.js 版本和线性内存页数，跨版本运行可去掉 `--check` 后检查像素、时序和状态。可用[打包脚本](../benchmarks/sequence/package_web_software.py)从固定提交重新构建、逐字节核对已测 Wasm 和 JS，并附带源码、许可证和重新构建说明。

```sh
python3 benchmarks/sequence/package_web_software.py --verified "$WEB_WORK" \
  --de265 "$DE265_RS_SOURCE_ARCHIVE" --output "$WEB_WORK/heic-software-development.zip"
```

本次开发包基于早于本报告的 `089a7ed`。如需重打相同的包，请把已解压的使用说明保存为 `$WEB_WORK/README.zh-CN.md`，运行当前打包脚本时另传 `--commit 089a7ed --guide "$WEB_WORK/README.zh-CN.md"`。
