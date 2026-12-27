# P14.3 可移植库和浏览器验收

**当前可交付范围为 Rust 容器与像素库、实验性的 HEIC WebCodecs 开发包。** 浏览器端由 Wasm 读取容器，浏览器的 `VideoDecoder` 解码 HEVC。部署前应检查配置支持，并为真实解码失败保留回退路径。Linux 原生 C ABI、编解码器插件、Go 和 Node 绑定分别验收，以下结果不能证明其他操作系统上的动态库兼容性。

## 构建与分发

[可移植工作流](../.github/workflows/p14-portable.yml)在 Ubuntu 24.04、Windows 2025 和 macOS 15 上运行 `heif-core`、`heif-pixels` 和 `heif-webcodecs` 的 Rust 测试，构建 `wasm32-unknown-unknown` 模块，再从暂存目录测试 JS 和 Wasm。这里不依赖机器上的 HEVC、AV1 原生编解码器。仅 Linux 任务上传开发归档，含 JS 模块、Wasm、两个许可文件、提交号与 SHA-256 清单。测试代码和样本不进入归档。

[首轮构建](https://github.com/lgdu/libheif-rs/actions/runs/52086988181)中，Ubuntu、Windows 通过 Rust 步骤，后续桥接步骤返回 101。首轮 macOS 任务已取消。Cargo 从包目录启动测试，原先的相对路径 `dist/heif_webcodecs.wasm` 解析到了错误的目录。在本地 Linux 复现了相同的退出码和 `ENOENT`。改用工作区绝对路径后，加载实际 Wasm 的桥接测试通过，暂存目录的 15 项 Node.js 测试全部通过。分别使用 `sha256sum` 和 `shasum -a 256` 复核了五个归档文件。Node.js 测试包含模拟解码器，真实出帧数据单独列在下节。

[修复后的首次构建](https://github.com/lgdu/libheif-rs/actions/runs/52087745167)对应提交 `4a877ca`。Ubuntu、Windows、macOS 的常规 Rust 测试分别通过 579、578、577 项。[本轮构建](https://github.com/lgdu/libheif-rs/actions/runs/52088951022)对应提交 `f47f946`，增加两项旧式序列、两项蒙版 Grid 和一项整图模板分块写入测试。常规 Rust 项数含文档测试。首次 Rust 测试明确跳过需要 Wasm 的一项，构建后再单独运行该项。

| 运行环境 | 常规 Rust | Wasm 桥接 | Node.js | 清单校验 |
|---|---:|---:|---:|---:|
| [Ubuntu 24.04 x86-64](https://github.com/lgdu/libheif-rs/actions/runs/52088951022/job/161062891292) | 584 | 1 | 15 | 5/5 |
| [Windows 2025 x86-64 MSVC](https://github.com/lgdu/libheif-rs/actions/runs/52088951022/job/161062891484) | 583 | 1 | 15 | 5/5 |
| [macOS 15 ARM64](https://github.com/lgdu/libheif-rs/actions/runs/52088951022/job/161062891550) | 582 | 1 | 15 | 5/5 |

Linux 多出一项依赖 `prefault` 的 x86-64 缓冲复用测试。macOS 的 ARM64 任务包含两项 NEON 对照测试，另有三项针对 x86-64 的用例仅在 Windows 和 Linux 上运行。

Linux 任务上传 `webcodecs-development`，保留 10 天。两次构建都已下载归档，分别核对 ZIP 摘要、五项清单、提交号、JS 和许可文件。两个解包后的模块各通过 15 项 Node.js 测试和 Rust 桥接测试。

| 提交 | 开发包 | ZIP 字节 | ZIP SHA-256 |
|---|---|---:|---|
| `4a877ca` | `17967431743` | 103,408 | `2039fc7bd2d1ec3dc27528b71861277a599aec55cdf514c10962015bf60aafc5` |
| `f47f946` | `17967961031` | 103,164 | `6f2c1737393f4b0d9a43dc7a372ea4dd98a7e76a3212a885e58b8f98647ad882` |

本地验收环境为 Linux x86-64 和 Node.js 24.22.3。工作流与本地使用的 Rust 版本不同，生成的 Wasm 摘要也不同。两个归档模块与本机模块分别执行了 106 份容器预检、81 组浏览器配置试验和 48 份实际播放测试。三次运行中每张结果表都逐字节一致，因此保留下文同一组 CSV。浏览器开发包不含软件 HEVC 解码器、AVIF 解码接口或完整 libheif C ABI。公开发行前应按目标平台重新验证浏览器编解码器、分发依赖和授权范围。

## 浏览器结果

[配置与输出](p14/webcodecs.csv)含 9 组输入、3 种浏览器配置、3 种加速偏好，共 81 条记录。9 组来自 7 个文件，含两份独立封面。每种偏好都校验输出帧数、宽高、时间戳和时长。加速偏好不能证明实际使用硬件。

| Linux 浏览器 | 每种偏好支持的配置 | 每种偏好完整解码 | 每种偏好出帧 |
|---|---:|---:|---:|
| Chromium 156.0.8078.79 | 0/9 | 0/9 | 0/56 |
| Firefox 153.0 默认 | 0/9 | 0/9 | 0/56 |
| Firefox 153.0，开启 `dom.media.webcodecs.h265.enabled` | 9/9 | 9/9 | 56/56 |

开启 H.265 后，5 组静图在优先硬件模式下与原版浏览器插件的 JS 输出逐字节一致。对照程序执行 [libheif 1.23.7 的浏览器解码函数](../benchmarks/sequence/web_oracle.py)，两端接收相同的配置和访问单元。Firefox 交付 BGRX，复制为 RGBA8。这个结果只覆盖浏览器的像素复制路径，不能据此推断原生高位深 YUV、HDR 色调映射或 C++ 插件的全部行为。PQ 转 RGBA 的颜色误差标作不可比较。

## 106 份公开输入

[容器预检](p14/web-public.csv)覆盖全部 106 份。[实际播放](p14/web-playback.csv)只覆盖预检通过的 48 份，在 Linux Firefox 153.0 启用 H.265 后执行。两表按来源、路径和裁剪标志逐项核对。

| 结果 | 文件数 | 核对内容 |
|---|---:|---|
| 静图交付 | 39 | 显示区域 RGBA 逐字节等于原版插件 JS 结果 |
| 动画交付 | 1 | 解封装核对每个样本的时间、同步点、长度与摘要，播放器完整输出 24 帧 |
| 配置通过，解码失败 | 8 | 全为单色 HEVC，覆盖 8、10、12 位。原版 JS 同样报 `EncodingError` |
| 静图布局未支持 | 54 | 依赖其他图像的主图 23 份，方向或像素比例 19 份，辅助图 10 份，偏移或非整数裁剪 2 份 |
| 控制输入 | 4 | 损坏文件 2 份、AVIF 1 份、带 HEIC 扩展名的 JPEG 1 份 |

预检中有 18 份左上角整数裁剪。54 份未支持的静图布局与 2 份不支持的控制输入合计 56 份 `unsupported-container`，另 2 份 `invalid`。三份新表与 [P11.8](webcodecs.zh-CN.md) 的对应记录逐字节一致。这里的 106 份包含控制输入，39 份静图和 1 份动画的成功记录不代表对整个 HEIC 规范的支持率。

## 复现

按 [WebCodecs 说明](webcodecs.zh-CN.md#复现)准备编解码依赖、浏览器、公开样本和 9 组本地输入。从仓库根目录执行，公开文件与原生参考像素留在本地。

```sh
rustup target add wasm32-unknown-unknown
bash benchmarks/sequence/build-webcodecs.sh
export HEIC_WASM="$PWD/target/webcodecs/heif_webcodecs.wasm"
cargo test --locked -p heif-webcodecs -- --ignored wasm_bridge
node --test crates/heif-webcodecs/webcodecs.test.mjs
python3 benchmarks/sequence/web_public.py
python3 benchmarks/sequence/webcodecs.py --chromium /usr/bin/chromium --public
for name in web-public web-playback webcodecs; do
  cmp "target/webcodecs/$name.csv" "docs/p14/$name.csv"
done
```

也可在归档有效期内复检工作流产物。先完成上述样本准备，使用相应源码版本的桥接测试和浏览器脚本。

```sh
archive="$(mktemp -d)"
gh run download 52088951022 --repo lgdu/libheif-rs \
  --name webcodecs-development --dir "$archive"
(cd "$archive" && sha256sum -c SHA256SUMS)
test "$(cat "$archive/COMMIT")" = f47f946af14edf129ced9c5abe647258fb9f272b
export HEIC_WASM="$archive/heif_webcodecs.wasm"
cp crates/heif-webcodecs/webcodecs.test.mjs "$archive/"
node --test "$archive/webcodecs.test.mjs"
cargo test --locked -p heif-webcodecs -- --ignored wasm_bridge
ln -s "$PWD/target/webcodecs/fixtures" "$archive/fixtures"
python3 benchmarks/sequence/web_public.py --work "$archive" --check
python3 benchmarks/sequence/webcodecs.py --work "$archive" --public \
  --chromium /usr/bin/chromium --check
```

浏览器版本、构建选项与系统解码能力均可能改变结果。跨环境比较时应分别检查能力查询、实际出帧和颜色输出。
