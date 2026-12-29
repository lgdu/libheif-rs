# P17.4　浏览器 HEIC 多轨动画、透明度、ICC LUT 与资源复用

[软件解码入口](../crates/heif-webcodecs/src/software.rs) · [JavaScript 接口](../crates/heif-webcodecs/webcodecs.mjs) · [逐帧对照](p17/web-tracks.csv) · [逐次资源记录](p17/web-usage.csv)

本轮扩展独立软件解码器。编译后的模块可以跨请求复用，每次读取文件都会建立独立的 Wasm 实例和线性内存。请成对更新 `webcodecs.mjs` 与 `heif_software.wasm`。浏览器原生 WebCodecs 桥 `createHeicReader()` 仍不支持辅助轨。

后续版本增加了[异步 Alpha 和编辑列表](p194-web.zh-CN.md)以及[分段输入、重复播放和原生单色解码失败后的可选回退](p20.zh-CN.md#p203浏览器分段输入和重复播放)。下文的单轮约束描述 P17.4 的测试范围。

## 在 Worker 中选轨

```js
import { createHeicAnimationDecoder } from "./webcodecs.mjs";

const play = await createHeicAnimationDecoder();
const limits = {
  maxMemoryBytes: 256 * 1024 ** 2,
  maxOutputBytes: 32 * 1024 ** 2,
  maxFrames: 300,
  maxTotalOutputBytes: 1024 ** 3,
};

self.onmessage = async ({ data: { bytes, trackId } }) => {
  const input = new Uint8Array(bytes);
  if (trackId === undefined) {
    self.postMessage({ tracks: play.listTracks(input, limits) });
    return;
  }
  const count = await play(input, {
    ...limits, trackId, colorSpace: "srgb",
    onFrame(frame) {
      self.postMessage({ frame }, [frame.data.buffer]);
    },
  });
  self.postMessage({ count });
};
```

`listTracks` 同步返回启用的 HEVC 主图轨，每条包含 `trackId`、`width`、`height` 和 `handler`。只列出 `pict` 或 `vide` 下所有描述均为 `hvc1` 的主轨，排除缩略图和辅助轨。列出轨道后，在调用解码时仍会验证其样本、引用、编解码配置和时间轴。示例需要调用方保存一份输入以便第二次发送。已知轨道 ID 时可以直接解码。省略 ID 或传 0 时必须只有一条符合条件的主轨。多条匹配返回 `unsupported-container`，指定不存在的 ID 或指定辅助轨返回 `invalid`。

主图与 Alpha 轨独立解码和排空，按显示顺序核对时间戳、时长和尺寸后合成。带 `prem` 引用的动画按 RGBA8 反预乘，零覆盖时 RGB 清零。深度轨不参与透明度合成。输出为单轮、零起点、连续显示时间的 RGBA8。仍不处理音频播放、空白段、倒放、仅供解码的前导样本和跨编码格式切换。输出时间单位为微秒。

每次等待 `onFrame` 完成再解下一帧。示例中的 `postMessage` 转移所有权，若页面处理较慢，可像[验证程序](../benchmarks/sequence/web_application.mjs)一样返回一个等页面确认后才完成的 Promise，避免消息积压。默认每帧有独立数据。只需同步处理或在回调内消费完全部像素时，可设置 `reuseOutput: true` 复用等长 JS 数组。回调结束后其内容可能被下一帧覆盖。尺寸改变导致字节数不同时以及原缓冲转移后会重新分配。需要保留历史帧时请复制数据或使用默认设置。

## 预算与色彩边界

* `maxMemoryBytes` 控制单实例 Wasm 线性内存，范围 4 MiB 至 2 GiB，默认 1 GiB，向下按 64 KiB 对齐。输入上限 256 MiB，预留至少 2 MiB 给栈与静态数据。主轨、Alpha 轨的配置与样本共用 256 MiB 预算。索引上限 16 MiB。
* `maxOutputBytes` 限制单帧可见 RGBA8，最高 256 MiB。动画还可用 `maxFrames` 设 1 至 100000 帧的上限，默认 100000 帧。`maxTotalOutputBytes` 是整轮输出的累计字节预算，默认 `Number.MAX_SAFE_INTEGER`。进入解码前逐帧核算，等于上限可通过，超出任一项均在首次交付前报 `limit`。Wasm 执行陷阱仍统一报告 `decode`。
* 默认 `colorSpace: "source"` 保留源色。选择 `"srgb"` 后，在原有 SDR NCLX 和矩阵曲线 ICC 之外支持 RGB 输入的 ICC `mft1`、`mft2`，优先相对色度 `A2B1`，缺失时用 `A2B0`。经输入曲线、三维四面体插值、输出曲线和 D50 XYZ 或 Lab 转 sRGB。网格各轴 2 至 65 点，16 位曲线每通道 2 至 4096 项。逐实例缓存 sRGB 输出表。尚未支持 `mAB`、`D2B`、CMYK 和 HDR 色调映射。不能处理的首选配置会报错。

## 交叉验证

[验收脚本](../benchmarks/sequence/web_tracks.py)在本地生成 8 位、10 位带 B 帧且帧时长可变的双轨动画。合并两份动画后，轨道 1、3 各有独立 Alpha。分轨选择时与单文件结果对照，再由[原版客户端](../benchmarks/sequence/web_animation.cc)通过 libheif 1.23.7 和 libde265 1.1.3 读取相同轨道，按帧比较可见 RGBA8、微秒时间和持续时长。预乘样例的参考像素由原版读取后用 Python 反预乘。透明帧在 Canvas 前校验全部直通道，写入 Canvas 后再校验 Alpha，避免 Canvas 内部预乘的舍入影响 RGB 比较。

四份生成的 ICC v2 配置分别采用 8 位或 16 位 LUT、XYZ 或 Lab PCS、9³ 网格和非线性输入曲线。以原版输出经 Pillow/LittleCMS 相对色度转换、禁用优化后的像素为参考。另保留 [P16.3](p163-web.zh-CN.md) 动画、静图、色彩与 4800 万像素 Grid 的预算验证。公开样本、生成的容器和参考像素仅放在本地。

另按[公开 HEIC 清单](../benchmarks/heic-public/samples.csv)复核 106 份输入的原生桥容器解析。48 份可提交 WebCodecs，56 份容器特性不支持，2 份无效，状态及配置与[原表](web-public.csv)相同。独立软件模块在 Node.js 复测其中 105 份非动画输入，101 份图像的尺寸及 RGBA8 摘要和 4 份预期拒绝与[浏览器静图基线](p15/web-software.csv)一致。

## 首帧与内存

以下实测使用源码 `b1ec7b5c51dbec707b6eb909640cff3386f33309` 构建的软件模块。Node.js、Chromium 和 Firefox 各执行 38 组，另重复 8 次。每个运行时首轮交付 209 帧，含复测共 341 帧，10 项预期拒绝均未交付帧。三端像素、时序和 Wasm 线性内存读数一致。首轮全部 198 帧动画与参考像素逐字节一致。11 份静图中 4 份完全相同，其余 7 份颜色转换的 RGB 单通道绝对误差上限为 1，Alpha 相同。P16.3 的 109 个成功输出逐帧与原表复核一致。

| 运行时 | 公开序列首帧 ms | 公开序列复用 ms | 透明动画首帧 ms | 透明动画复用 ms | 48 MP Grid 首帧 ms | Grid 线性内存 MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Node.js 24.22.3 | 165.00 | 99.23 | 6.96 | 55.30 | 23252.19 | 198.00 |
| Chromium 156.0.8078.79 | 305.50 | 167.20 | 95.60 | 316.60 | 12601.10 | 198.00 |
| Firefox 153.0 | 252.00 | 262.00 | 73.00 | 121.00 | 78676.00 | 198.00 |

首帧从文件和编译后的 Wasm 模块就绪时开始计时。浏览器统计新 Worker 的启动、解析、解码和首帧传回主线程，截止于收到帧对象，排除 Canvas 绘制及摘要计算。Node.js 在同线程计时至首个回调。两种动画每项列三次中位数，Grid 只测一次。运行环境为共享的 Linux x86-64 测试机，其他构建并发进行，首帧耗时仅用于记录本次环境。

24 帧公开序列为 640 × 480，10 位透明动画为 64 × 64。默认模式逐帧转移缓冲，复用模式在 Worker 内复用 JS 数组并通过结构化克隆回传副本。跨帧复用使解码侧的输出数组从 24 个或 9 个减到 1 个，页面仍会收到独立副本。10 位复用组还开启 sRGB 转换。这里的对象计数不能直接换算成时间收益或浏览器内存降幅。

Grid 输出 8064 × 6048，单份可见 RGBA8 为 195084288 字节。128 MiB 线性预算或单帧预算少 1 字节时拒绝，256 MiB 线性预算和恰好一帧的输出预算则成功。表内线性内存取帧交付时 Wasm 内存长度的最大值。JS 输入、输出副本、Worker 消息、浏览器堆和 Canvas 不在该范围内，本轮未测浏览器进程 RSS。

## 复现

在完整仓库中按 [P16.3](p163-web.zh-CN.md) 准备 Rust 1.85.0、wasm32-unknown-unknown 标准库、libde265-rs v0.1.2 正式源包、原版安装前缀、公开样本缓存、静图参考程序和 Playwright 两种浏览器。另需 Node.js、Pillow、NumPy 与 LittleCMS。使用 `PREFIX` 和 `DE265_RS_SOURCE_ARCHIVE` 指定原版安装前缀与解码器源包。

```sh
export RUSTUP_TOOLCHAIN=1.85.0 WEB_WORK="$PWD/target/webcodecs"
HEIF_PREFIX="$PREFIX" bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/web_fixtures.py --prefix "$PREFIX" --output "$WEB_WORK/fixtures"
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
python3 benchmarks/sequence/web_public.py --check
python3 benchmarks/sequence/web_software.py --node-only
python3 benchmarks/sequence/web_tracks.py --chromium /usr/bin/chromium --check
```

`--check` 跳过首次交付时间和运行时版本，仍检查帧摘要、色彩误差、预算状态、线性内存及输出缓冲数量。跨工具链重测时可去掉该参数，单独复核资源差异。开发包的离线重建步骤见包内 `BUILD.md`。
