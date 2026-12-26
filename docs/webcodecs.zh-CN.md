# P11.8　浏览器中的 HEIC 解码

[heif-webcodecs](../crates/heif-webcodecs) 是可选的 WebAssembly 包。Rust 读取 HEIF 容器和 HEVC 配置，浏览器的 `VideoDecoder` 接收带长度前缀的访问单元。默认原生构建及其解码选择保持不变。

**本次实测只有开启 H.265 的 Firefox 能出帧。** 此环境下，39 份公开静图与 libheif 1.23.7 的浏览器插件 JS 输出逐字节一致。公开动画完整交付 24 帧。8 份单色图通过了能力查询，实际解码均失败。应用应同时处理配置拒绝和解码失败。

## 如何使用

在仓库根目录运行以下命令。将产出的 `webcodecs.mjs` 和 `heif_webcodecs.wasm` 放在同一目录，通过 HTTPS 或 localhost 加载。也可传入已编译的 `WebAssembly.Module` 或 Wasm 字节。

```sh
rustup target add wasm32-unknown-unknown
bash benchmarks/sequence/build-webcodecs.sh
ls target/webcodecs/{webcodecs.mjs,heif_webcodecs.wasm}
```

```js
import { createHeicReader } from "./webcodecs.mjs";

const reader = await createHeicReader();
export async function readFile(file, onFrame, signal, movie = false) {
  const bytes = new Uint8Array(await file.arrayBuffer());
  const options = { movie, hardwareAcceleration: "no-preference" };
  const capabilities = await reader.probe(bytes, options);
  if (capabilities.some(c => c.status !== "supported")) return { capabilities, frames: 0 };
  const frames = await reader.decode(bytes, { ...options, onFrame, signal, timeoutMs: 30000 });
  return { capabilities, frames };
}
```

- `movie: false` 读不透明 `hvc1` 主图，`true` 读 HEVC 序列的首轮。`demux` 可单独读取配置、裁剪和压缩样本。默认加速偏好为 `prefer-hardware`。每个文件使用独立内存，重用编译好的模块。`probe` 和 `decode` 分别解析，直接 `decode` 也会检查配置。
- `onFrame(frame, index)` 按显示顺序调用，索引从 0 开始，等待回调完成后才交付下一帧。`timestamp` 和 `duration` 为微秒，静图均为零。动画按相邻显示边界取整。支持变帧率、B 帧和在独立随机访问点切换样本描述。切换前排空，随后重建解码器。
- `data` 是调用者可保留的 `Uint8Array`。按 `planes` 内的 `offset` 和 `stride` 读取，单位为字节。可直接复制 I420、I422、I444、对应 P10/P12 和 NV12 平面。其余可读表面请求 RGBA，格式不可见时尝试 OffscreenCanvas。`sourceFormat` 和 `colorSpace` 来自浏览器交付的帧，`format` 描述实际复制格式。RGBA 为 8 位，不能据此验证 HDR 保真度。
- `probe` 可能返回 `unavailable`、`unsupported` 或 `supported`。解码时 `HeicError.code` 还区分 `invalid`、`unsupported-container`、`limit`、`config`、`decode`、`copy`、`surface`、`dimensions`、`timestamp`、`missing` 和 `timeout`。异常保留底层 `cause`。取消返回 `signal.reason`，用户回调异常原样传递。已开始执行的用户回调由调用方负责停止。没有自动切换到其他解码器。
- 仅支持单层、带外参数集、单样本单图像、方形像素及静图左上角整数 `clap`。尚未接入 Grid、辅助图、方向变换、任意裁剪、复杂剪辑或仅解码不显示的样本。容器与 NAL 边界由 Rust 校验，SPS 与压缩数据的可解码性还要由浏览器验证。
- 输入和累计压缩数据各限制为 256 MiB，最多 100,000 帧、16 MiB 轨道索引、每帧 142,606,336 像素、每次像素复制 256 MiB。提交队列达到 8 或有 4 帧待交付时暂停提交，排空时突发积压超过 32 帧会终止。这些限制不含浏览器内部的解码缓冲。默认 30 秒超时覆盖异步解码和回调。同步解析无法被信号中途打断，大文件宜使用 Worker。

## 浏览器与原版对照

[9 组输入](web-native.csv)来自 7 个文件。两份动画另有独立封面。包括 8、10 位静图、变帧率、8 个 B 帧、PQ 底图和公开的 `image-sequence.heics`。三种加速偏好分别为优先硬件、无偏好、优先软件。偏好不证明实际使用了硬件。

| Linux 无头浏览器 | 每种偏好支持的配置 | 每种偏好的完整解码 | 实际帧数 |
|---|---:|---:|---:|
| Chromium 156.0.8078.79 | 0/9 | 0/9 | 0 |
| Firefox 153.0 默认 | 0/9 | 0/9 | 0 |
| Firefox 153.0 开启 `dom.media.webcodecs.h265.enabled` | 9/9 | 9/9 | 56/56 |

1. [原生对照](web-native.csv)以 libheif 1.23.7 加 libde265、FFmpeg 7.1.5 读取同一输入。56 帧的 18,649,344 个原生 YUV 分量样本及显示时间戳完全一致。FFprobe 对两条重排变帧率轨道报告固定时长，帧时长以原版和写入的 `stts` 对照。
2. [浏览器结果](webcodecs.csv)共 81 行，记录能力、实际出帧、尺寸与时序检查后的帧数。启用 H.265 后，5 个静图主项在 `prefer-hardware` 下与[原版 EM_JS](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/plugins/decoder_webcodecs.cc) 的 RGBA 字节全部相同。[对照程序](../benchmarks/sequence/web_oracle.py)校验原版源文件 SHA-256，执行其中的解码函数，传入相同的 codec、hvcC 和访问单元。范围仅限浏览器端，未执行上游 Emscripten C++ 的 SPS 重组、平面复制或范围归一化。动画单独比较时序、出帧数与原生参考转换。
3. Firefox 输出 BGRX，再复制为 RGBA。对 55 个 SDR 帧的 31,538,688 个 RGB 分量，采用最近邻色度和浏览器标注的 BT.709 有限范围，平均绝对差 0.678，最大差 53。按输入标注转换则为 10.426 和 22，缺失矩阵的 `example` 假设 BT.709。两种口径均以 8 位色阶计，按分量加权，衡量颜色转换差异。PQ 转 RGB 涉及色调映射，标为不可比。没有将 RGB 误差用作原生 YUV 一致性证据。

## 106 份公开 HEIC 集合

[逐文件解析](web-public.csv)按第一次拒绝的原因分类。[浏览器实测](web-playback.csv)仅对解析通过的 48 份执行，使用启用 H.265 的 Firefox 和优先硬件设置。与前述 9 组有交集，数量分别统计。

| 结果 | 文件数 | 验证内容 |
|---|---:|---|
| 静图出帧 | 39 | 8、10、12 位来源，RGBA 全部与上游 JS 一致。含 14 个左上角裁剪，按原版输出的相同矩形比对 |
| 动画出帧 | 1 | 24 帧、2 秒，压缩包摘要、时间、关键帧、出帧顺序核对通过 |
| 支持查询成功，解码失败 | 8 | 全部为单色 HEVC。上游 JS 同样报 `EncodingError`。默认原生路径可解 |
| 尚未接入的静图布局 | 54 | 依赖其他图像的主图 23、方向或像素比例 19、辅助图 10、裁剪 2 |
| 对照输入 | 4 | 两份损坏文件、一份 AVIF 和一份扩展名为 HEIC 的 JPEG |

默认原生路径另跑 [106 份公开 HEIC](heic-public.csv) 和 [251 份官方 AVIF](avif-official.csv)，沿用 [P10 回归清单](p10-regression.csv)的前 9 组、13 张表共 1,918 行。记录已知拒绝和单侧可读结果。浏览器后端暂不处理 AVIF。

## 复现

需要 Node.js、Python Playwright 1.62.0、Firefox、Chromium、FFmpeg/FFprobe、libheif 1.23.7 的源树及原生构建。按[原版构建脚本](../benchmarks/libheif/build.sh)准备依赖，先构建前文的 Wasm 模块。运行浏览器时使用本地路由提供测试输入，原图和解码数据只保留在本地工作目录。

```sh
cargo test --locked -p heif-webcodecs
export HEIC_WASM="$PWD/target/webcodecs/heif_webcodecs.wasm"
cargo test --locked -p heif-webcodecs -- --ignored wasm_bridge
node --test crates/heif-webcodecs/webcodecs.test.mjs
bash benchmarks/sequence/build.sh
bash benchmarks/heic-public/build.sh
python3 benchmarks/heic-public/replay.py --download --check
python3 benchmarks/sequence/web_fixtures.py --ffmpeg
python3 benchmarks/sequence/web_public.py --check
python3 -m playwright install firefox
python3 benchmarks/sequence/webcodecs.py --chromium /usr/bin/chromium --public
```

`web_fixtures.py` 和 `webcodecs.py` 可加 `--check` 逐字节复核相同环境的结果，版本和浏览器支持差异也会导致对照失败。CI 使用实际 Wasm 解析并用可控的模拟解码器检查排空、队列、异常、超时、取消与释放。真实浏览器数据来自独立运行。后续优先复测其他系统的单色支持、原生 YUV 表面、硬件解码和色彩管理。
