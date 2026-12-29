# P13.3 Linux 构建、安装与命令行兼容性

适用范围是 Linux x86-64 和 ARM64 原生构建，目标 ABI 为 libheif 1.23.7。Rust `heif-capi` 默认同时提供 `libheif.so.1` 和 `libheif.a`。安装头文件、命令行前端、heifio 和五个可装载模块复用该版本的上游源码。构建不会链接上游 C++ 核心库。用原版客户端切换动态库，能直接检查调用约定、参数和文件结果。工具前端本身仍是 C++。

## 在隔离目录试用

需要 Rust 1.85 或更新版本、Cargo、CMake 3.21 或更新版本、Make、C++20、pkg-config。四个内建适配器依赖 libde265、dav1d、x265 和 libaom 的开发包。生成所有工具还需要 PNG 和 SDL2。JPEG、WebP、TIFF 输入输出按 heifio 的探测结果启用。下面是 Ubuntu 24.04 的安装示例。Rust 库的元数据压缩使用 miniz_oxide 和 brotli。

```sh
sudo apt-get install build-essential cmake pkg-config libde265-dev libdav1d-dev \
  libx265-dev libaom-dev libpng-dev libsdl2-dev libjpeg-dev libwebp-dev libtiff-dev
prefix="$PWD/target/install/release"
cmake --preset release -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib
cmake --build --preset release --parallel 4
cmake --install target/cmake/release
"$prefix/bin/heif-info" --version
"$prefix/bin/heif-dec" --list-decoders
PKG_CONFIG_PATH="$prefix/lib/pkgconfig" pkg-config --modversion libheif
```

- 首次配置会下载并核验固定归档的 SHA-256。可用 `-DLIBHEIF_SOURCE=/absolute/path/libheif-1.23.7` 指向可信的已展开源码。离线时还需预先缓存 Cargo.lock 中的依赖。若使用现有基准缓存，路径是 `$PWD/target/libheif-bench/libheif-1.23.7`。
- 库与系统原版使用同一 SONAME。给每个预设使用独立安装前缀，避免混入其他版本的模块。前缀在配置时确定。安装好的工具用相对 RPATH 查找同一目录树中的库。可用 `ldd "$prefix/bin/heif-info"` 复核，外部设置的 `LD_LIBRARY_PATH` 也会影响选择。
- 对于 `develop`、`testing`，在构建后运行 `ctest --preset develop` 或 `ctest --preset testing`。静态链接 libheif 时仍需安装各编解码器的开发包。分发原生编解码器或工具时须单独核对其许可证。

## 同时导出动态库和静态库

从 main 生成的 [Linux SDK](../tools/release/README.md) 在 Ubuntu 24.04 上用随包的 libde265-rs 和系统 `libdav1d7` 解码。`libheif.so.1` 在首次查询对应编码器时才加载 `libx265-199` 或 `libaom3`。列举全部编码器会查询两者。若某个运行库不兼容或未安装，该编码器在此库实例中不可用，另一编码器和解码仍可用。重新启动应用前装好所需的运行库。`libheif.a`、普通 Cargo 及 CMake 构建继续直接链接编解码器。已发布的 v0.1.0 归档保持原有依赖。

在 main 分支执行 `cargo build --release --locked -p heif-capi`，即可在 `target/release` 中得到两个文件。Linux 对应 `libheif.so` 和 `libheif.a`，macOS 对应 `libheif.dylib` 和 `libheif.a`，Windows GNU 对应 `heif.dll` 和 `libheif.a`。Windows 的 `libheif.dll.a` 是动态库的导入库。手动链接静态库时，使用 `cargo rustc --release --locked -p heif-capi --lib -- --print native-static-libs` 查看本平台还需要的库。

建议 C/C++ 客户端使用上面的 CMake 安装步骤，取得版本头文件、Linux SONAME 链接和包配置。安装后可以把整个目录移至目标路径，再链接应用。

```sh
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
cc app.c $(pkg-config --cflags --libs libheif) -Wl,-rpath,"$prefix/lib" -o app
cc app.c $(pkg-config --cflags --libs libheif-static) -o app-static
ldd ./app-static
```

- `pkg-config --static libheif` 会补充依赖，同时存在两种库时，链接器仍可能优先选择共享库。`libheif-static` 直接指定归档路径。路径含空格时推荐使用 CMake，避免 shell 单词拆分。
- 为使用方设置 `CMAKE_PREFIX_PATH`，运行 `find_package(libheif 1.23.7 CONFIG REQUIRED)` 后，选择 `target_link_libraries(app PRIVATE libheif::heif)` 或 `target_link_libraries(app PRIVATE libheif::heif_static)`。
- [Linux SDK 示例](../examples/cmake)用同一份 C 源码生成两个程序。CTest 先用 `ldd` 校验实际加载的 libheif 和 HEVC 解码器路径，再比较 HEIC 和 AVIF 的 RGBA8 尺寸与像素摘要。静态程序也会核对没有加载 `libheif.so`。示例显式设置 `BUILD_RPATH`，避免当 SDK 目录已在编译器默认搜索路径中时，运行程序却加载了同名的系统库。部署时请另外检查安装路径与 `LD_LIBRARY_PATH`。
- 从 CMake 安装的静态库以及 macOS、Windows 开发包会在使用方查找外部编解码器。编译应用前安装对应开发包，非标准路径可将其 `lib/pkgconfig` 加入 `PKG_CONFIG_PATH`。CMake 也能使用工具链的常规库目录。共享库客户无需编解码器的头文件，运行时要能加载对应动态库。Linux 预构建 SDK 保留随包解码器的相对位置。
- `BUILD_SHARED_LIBS` 和 `BUILD_STATIC_LIBS` 默认均为 `ON`。单独生成动态库可设 `-DBUILD_STATIC_LIBS=OFF`。单独生成静态库时，在新目录配置 `-DBUILD_SHARED_LIBS=OFF`，保持工具和动态插件关闭。若使用预设，也可直接选 `fuzzing`。
- `libheif.a` 包含 Rust 核心和默认的 sharpyuv-rs。使用外部编解码器，应用可以继续动态链接 libde265、x265、dav1d、libaom 等。默认 Linux SDK 的静态链接入口将随包 libde265-rs 的目录写入应用运行时搜索路径。移动已链接的应用时需检查该路径。分发静态链接的应用前请核对 [LGPL 重新链接要求](../LICENSE)及各编解码器的许可。
- `WITH_LIBSHARPYUV=ON` 默认选择纯 Rust。`WITH_LIBSHARPYUV_SYSTEM=ON` 显式链接系统 C 库。`WITH_LIBSHARPYUV_INTERNAL=ON` 可通过 `SHARPYUV_INTERNAL_DIR` 指定已构建的 C 静态库。后两项互斥。设置 `WITH_LIBSHARPYUV=OFF` 可与关闭该功能的原版对照。

[安装验收](../benchmarks/c-api/p201_linkage.py)检查每个库的 466 个稳定 C 符号，分别通过 pkg-config 和 CMake 编译 C 和 C++ 客户端，并校验 HEIC、AVIF 的像素和实际加载的依赖。旧版 v0.1.0 下载包仅包含共享库。

## 五个预设

[配置](../CMakePresets.json)与原版清单按名称对齐。[安装检查](../benchmarks/c-api/package.sh)比较共用缓存项，构建后核对产物、共享库 SONAME、头文件、别名、pkg-config、静态链接及 CTest。[两架构实测表](p13-presets.csv)中的工具数量不含别名。

| 预设 | 库 | 加载外部模块 | 头压缩 | 工具和测试 |
|---|---|---|---|---|
| `release` | Release 共享 | 开，默认装 5 个 | 开 | 默认 6 个，验收加开 Bayer 工具，共 7 个 |
| `release-noplugins` | Release 共享 | 关 | 关 | 6 个，关闭非压缩 CLI 选项 |
| `develop` | Debug 共享 | 关 | 开 | 7 个，元数据扩展与 CTest |
| `testing` | Debug 共享 | 关 | 关 | 6 个，元数据扩展与 CTest |
| `fuzzing` | Debug 静态 | 关 | 开 | C 客户端链接及运行，不安装工具 |

`BUILD_TESTING` 驱动 Rust C ABI 测试。上游 Catch2 的逐例移植进度另见[测试矩阵](compatibility/test-cases.csv)。`fuzzing` 只验证静态库入口，未接入上游专用编译选项和 C++ 驱动。`WITH_FUZZERS=ON` 会明确报错。`WITH_UNCOMPRESSED_CODEC` 控制前端相关选项，Rust 核心仍内建非压缩布局。实验开关仅覆盖下文的元数据功能。各预设未复刻全部可选后端，详见[配置逐项状态](compatibility/config.csv)。

## 插件安装与选择

`ENABLE_PLUGIN_LOADING` 同时控制自动发现和显式动态加载，关闭后仍可使用内置编解码器及静态注册。直接运行 Cargo 时默认保留显式加载，自动发现需要 `plugin-discovery`。两种入口的默认值不同。

| 设置 | 行为 |
|---|---|
| `PLUGIN_DIRECTORY` | 编译时默认搜索路径，要求一个绝对路径。默认是安装库目录下的 `libheif` |
| `PLUGIN_INSTALL_DIRECTORY` | 只改变安装位置。空值跟随默认搜索路径，相对路径基于配置时前缀 |
| `DESTDIR` | 在安装前缀外增加临时打包根目录，保留编译时路径 |
| `LIBHEIF_PLUGIN_PATH` | 运行时覆盖搜索目录，按冒号分隔。只使用可信的本地目录，扫描会执行原生代码 |

[模块安装规则](../cmake/Plugins.cmake)接受 `WITH_AOM_DECODER_PLUGIN`、`WITH_AOM_ENCODER_PLUGIN`、`WITH_DAV1D_PLUGIN`、`WITH_LIBDE265_PLUGIN` 和 `WITH_X265_PLUGIN`。下例只装 AV1 解码模块，保留内置适配器。

```sh
prefix="$PWD/target/install/av1-modules"
cmake --preset release -B target/cmake/av1-modules \
  -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
  -DPLUGIN_INSTALL_DIRECTORY=lib/codec-overrides \
  -DWITH_X265_PLUGIN=OFF -DWITH_LIBDE265_PLUGIN=OFF -DWITH_AOM_ENCODER_PLUGIN=OFF
cmake --build target/cmake/av1-modules --parallel 4
cmake --install target/cmake/av1-modules
LIBHEIF_PLUGIN_PATH="$prefix/lib/codec-overrides" "$prefix/bin/heif-dec" --list-decoders
```

[原版 C 客户端](../benchmarks/c-api/package.c)核对默认目录、环境覆盖、自动发现、五模块显式加载与释放、禁用后的错误码。另在全量安装后重新配置，新暂存目录只允许存在 `libheif-aomdec.so` 和 `libheif-dav1d.so` 两个插件。旧安装目录需自行清理过时模块，CMake 不会移除旧文件。

本轮发现，打包版自动装载的 dav1d 插件与内置解码器同名，按模块优先级选取会让 42 份 AVIF 的结果改变。模块直接解码单一数据包，无法代替主图的透明层、裁剪、旋转和空间层选择。[选择规则](../crates/heif-capi/src/plugins/decoder.rs)在 `bundled-plugins` 中保留同名内置路径，其他解码器仍可按 ID 选择。独立的 `plugin-discovery` 构建用外部 dav1d 回调验证延迟输出与 PNG 字节。安装版另测 `--decoder aom`。复杂图像经任意第三方插件转换像素的能力仍待验证。

## 命令行对照范围

[对照程序](../benchmarks/c-api/package_cli.py)在每台机器上让同一工具分别加载 Rust 库和上游库，检查 `ldd` 实际解析到的库。工具为 `heif-info`、`heif-dec`、`heif-enc`、`heif-test`、`heif-thumbnailer`、`heif-view` 和 `heif-gen-bayer`。`heif-convert` 是指向 `heif-dec` 的相对符号链接。

- [release 选项](p13-options.csv)与 [develop 选项](p13-development.csv)逐项保留工具名、上游源码位置、退出码和输出比较。125 个长选项与 43 个短选项按拼写计数。需要参数时测试缺参，其他选项附加 `-h`。两套库在相同前端下逐项比较标准输出和错误输出。稳定配置识别 159 个，另 9 个双方均报告不可用。开发配置识别全部 168 个。两架构结果相同才合并为一张表。
- [25 组稳定配置对照](p13-commands.csv)包含 8 个帮助入口、3 个内置编解码器列表、一组完整选项检查、HEIC 与 AVIF 各 5 组读写、1 组压缩元数据、2 组 Bayer。列表对照隔离外部插件，检查 dav1d 的头文件 API 版本、libde265 的运行时版本和 `uncompressed` 标识。旧 Rust 的 `unci` 输入仍可使用。
- 图像用 96×64 合成 PNG，双方分别编码，再由两套库交叉读取。核对编码文件大小、图像信息、可见 YUV、解码 PNG 和缩略图。Bayer 用 RGGB 的 8 位和 12 位平面逐字节核对。`heif-view` 使用 SDL 的无窗口驱动，未检验真实屏幕显示。
- [5 组开发配置对照](p13-metadata.csv)包含选项检查和四组互读，覆盖三分量 GIMI 标识、命名 MIME 和 Turtle 附件、JSON 与二进制 WebVMT 元数据轨。开发构建在[构建目录中的源码副本](../cmake/MetadataCLI.cmake)选择性启用这九个选项对应的稳定 ABI 调用。上游源码保持原样。`tili` 和金字塔组的实验接口未接入。
- `WITH_HEADER_COMPRESSION` 开启时，对照 deflate、zlib、Brotli 三种方法，检查类型、原始载荷、解压长度和字节。[原版 1.23.7 的 XMP 写入路径](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/context.cc#L1970-L1996)中，`heif_context_add_XMP_metadata2` 将 zlib 数据标为 deflate，并把 Brotli 请求写成明文。保留这项差异。双方用通用 MIME 写入和 `cdsc` 关联做双向互读，另用两库读回 Rust 的专用 XMP 写入。

逐项验证范围见[命令行矩阵](compatibility/cli.csv)。仅识别选项不能证明任意参数组合、全部输入格式或显示设备上的行为已经一致。

## 双架构回归

[P13.4 复测](https://github.com/lgdu/libheif-rs/actions/runs/52043694973)基于 [a3eb145](https://github.com/lgdu/libheif-rs/tree/a3eb145b2d566944f91ae1a93ad6fcfdc8c70d74)，与 [P13.3 首次验收](https://github.com/lgdu/libheif-rs/actions/runs/52035964731)一样使用 GitHub 托管的 Ubuntu 24.04 原生机器。两种架构分别构建 libheif 1.23.7 与 libde265 1.1.3。切换提供库时复用同一个 C 客户端，读取样本前校验摘要。普通库与安装版均验主图，安装版只复用同一客户端生成的原版对照数据。动画回归、质量与大小检查用普通库执行。归档仅包含报告和测试输出。

| 每种架构的[主图记录](c-read.csv) | 路径数 | 像素完全相同 | 双方拒读 | 仅 Rust 读出 | 仅原版读出 |
|---|---:|---:|---:|---:|---:|
| 公开 HEIC | 106 | 103 | 3 | 0 | 0 |
| 官方 AVIF | 251 | 247 | 3 | 1 | 0 |
| 合计 | 357 | 350 | 6 | 1 | 0 |

仅 Rust 可读的条目为 `quebec_3layer_op2.avif`。两台机器上的普通库和安装版均与原有逐文件结果一致。[公开动画的 119 帧](c-sequences-public.csv)分别核对可见 YUV 与时长。

### 安装工具直接读取公开样本

[命令行回归](../benchmarks/c-api/package_public.py)沿用同一份样本清单。每个命令由独立进程执行，对照实际的标准输出。[逐平台结果](p13-cli-public.csv)单列，未用于扩大主图通过数。

| 操作 | HEIC | AVIF |
|---|---|---|
| `heif-info` 比对完整信息文本 | 103 份相同，2 份共同拒读，1 份仅原版列出头信息 | 250 份相同，1 份共同拒读 |
| `heif-test --decode-img ID` 比对所有原生平面 | 103/103 逐字节一致 | 247/248 逐字节一致，1 份仅 Rust 输出像素 |

- `stereo_pair.heic` 通过两个已知的 UUID 属性传递相机参数。Rust 将它们按 `cmin` 和 `cmex` 解析后，两幅图的内参和旋转矩阵都与原版相同。[改写测试](../crates/heif-core/tests/pair/relationships.rs)检查原样保留、删除、替换、无关 UUID 与重复属性。
- `broken-truncated.heic` 的头信息在原版可见，Rust 在读取时即拒绝不完整文件。双方都不能解码该主图。`colors-animated-8bpc-audio.avif` 在 P13.4 已对齐，C 客户端与原版均列出 `pict` 轨并忽略 `soun/mp4a` 轨。直接比对完整输出。Rust 原生接口仍可枚举音轨。
- 六个双方拒读的文件无可用主图 ID，仅运行信息命令。其余 351 份按主图 ID 核对实际输出长度与 SHA-256。`quebec_3layer_op2.avif` 的原版命令退出码为 0 但输出为空，Rust 输出 98,280 字节。仅凭退出码会误判这项。

### ARM64 条件测试

[实测记录](https://github.com/lgdu/libheif-rs/actions/runs/52035967722)与公开样本使用相同提交。[工作流](../.github/workflows/p13-conditional.yml)在原生 ARM64 的 Debian 13 容器中重建依赖与上游测试输入。可手动运行 `gh workflow run p13-conditional.yml --ref main`。测试要求与复现入口见[发布前验收](release.zh-CN.md#复跑与证据)。独立的 [x86-64 清单](p13-conditional.csv)使用本地 Linux 环境。[ARM64 清单](p13-conditional-arm64.csv)把 AVX2 的两项换成对应的 NEON 测试。两边按包、测试程序和名称匹配工作区的全部忽略项，重复或漏项都会失败。

| 类别 | x86-64 | ARM64 |
|---|---:|---:|
| 常规 Rust 测试 | 1,075 | 1,077 |
| 固定原版对照 | 24 | 24 |
| 上游输入与本地文件类型 | 29 | 29 |
| 参数、合成样例导出和 WebCodecs 桥 | 6 | 6 |
| 其他 AV1 编码器 | 1 | 1 |
| 仅 8 位的 x265、libaom | 2 | 2 |
| HEIC、AVIF 的 HDR 矩阵路径 | 2 | 2 |
| 条件测试小计 | 64 | 64 |

常规测试按包、测试程序和名称核对后，有 1,069 项共同用例。其余 6 项 x86-64 和 8 项 ARM64 用例覆盖各自的颜色转换、HDR 和写入路径。常规测试数已包含新增的旧式相机 UUID 回归。

- [NEON 测试](../crates/native/hdr/neon/tests.rs)在 Release 模式用 4000×2754 底图的半尺寸及非整数缩放增益图，对照 P3 到 BT.2020 的标量输出。检查首、中、末行与两个写入方向的 RGB16 字节。Node 验证 WebCodecs 的 Wasm 桥，真实浏览器另计。
- 原版 OpenJPH 0.21.2 探针与显式传入版本宏的辅助构建分开。仅 8 位的 x265 测试同时隔离版本化和无版本共享库名，防止运行时查询落到系统多位深库。
- [VVdeC 分派对照](https://github.com/lgdu/libheif-rs/actions/runs/52032583962)中，ARM64 自动分派和显式 NEON 都有 3/12 个 VVC 测试与 FFmpeg 的像素不同。改用 VVdeC 标量路径后 12/12 一致。切换 FFmpeg 的 SIMD 没有改变结论。
- [Rust 桥](../crates/heif-vvc/bridge.cc)只在 AArch64 使用 VVdeC 3.3.0 时选择标量路径。未测这一选择的耗时影响。[九组参数对照](p13-vvc-arm64.csv)同时记录未修改的原版默认输出、仅把 VVdeC 切到标量的独立参考库，以及原版的 FFmpeg 后端。每组原始平面为 24,576 字节。6 组与默认分派有差异，最大单字节差 254。与标量参考及 FFmpeg 均逐字节相同。第十组 uvg266 无损输入触发已知双端拒读，按拒读验证，无像素计数。这些 VVC 对照独立于 HEIC 和 AVIF 样本。
