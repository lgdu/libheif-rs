# P17.1　隔离重建、后端选择与动态插件

Linux 开发包面向 Ubuntu 24.04 的 x86-64 和 ARM64。请使用独立目录，保留系统的 libheif。压缩包的文件名沿用 P13 约定，实际版本由 `COMMIT` 标识。默认导出 466 个稳定符号，实验图像接口单独构建。

[两份归档](p17/candidates.csv)均来自 [4e608f3](https://github.com/lgdu/libheif-rs/tree/4e608f3a5b061d96e96a8f2e9be1ada1fc434a95)。独立检查每份归档内 42 个常规文件的摘要、动态链接信息、架构和符号表。各自记录 22 个直接使用或提供运行库的发行版软件包、9 个运行库的实际提供者和 Rust 1.101.0。两份清单都包含带 PPA 版本号的 Git，Ubuntu 默认软件源未必能提供完全相同的包，精确复建需准备对应的软件源或缓存。

## 选择解码器

从解压后的目录编译[随包示例](../benchmarks/c-api/p171_select.c)。用进程局部搜索路径指定 SDK 和自行编译的原版 libde265 1.1.3。示例无参数时列出可用 ID，带参数时将 ID 写进 `heif_decoding_options.decoder_id`，输出尺寸和有效 RGBA8 像素摘要。

```sh
sha256sum -c SHA256SUMS
export PKG_CONFIG_PATH="$PWD/lib/pkgconfig"
export LD_LIBRARY_PATH="$PWD/lib:$DE265_PREFIX/lib"
cc -std=c11 p171_select.c $(pkg-config --libs --cflags libheif) -o select-decoder
./select-decoder
./select-decoder libde265 "$HEIC"
./select-decoder dav1d "$AVIF"
```

`libde265` 选择 HEVC 解码插件。SDK 的运行依赖是原版 `libde265.so.0`，高性能对比所用的 libde265-rs v0.1.2 在[基准环境](../benchmarks/heic-public/build-perf.sh)单独配置。只改插件 ID 无法切换底层库。

## 复建和检查

[打包程序](../benchmarks/c-api/candidate.sh)记录直接使用的工具、开发包和动态加载的运行库。包括多架构包名、发行版版本、两个上游源码归档的 SHA-256、Cargo.lock 摘要、Rust 工具链版本及动态库与提供者的映射。构建时另存 `BUILD.txt`、`NEEDED` 和 `DEPENDENCIES.sha256`，便于比对同名运行库。

在同架构的隔离环境中，指定 `SDK` 为解压的绝对路径，运行以下命令。第一步只打印安装命令。使用包含对应版本的软件源快照准备依赖，按 BUILD.txt 安装指定的 Rust 工具链。在全新源码副本中执行复建。复建脚本下载并校验两个上游归档，重新编译 Rust 动态库，核对依赖版本，用随包头文件连接重新构建的库并执行客户端测试。

```sh
python3 "$SDK/p171_rebuild.py" apt
git clone https://github.com/lgdu/libheif-rs.git p17-rebuild
cd p17-rebuild
git checkout --detach "$(cat "$SDK/COMMIT")"
export RUSTUP_TOOLCHAIN=$(awk '/^release:/ {print $2}' "$SDK/BUILD.txt")
python3 "$SDK/p171_rebuild.py" build
```

流水线的 `replay` 在相同的隔离工作区复用已经校验的原生依赖，使用新 Cargo 构建目录，不重装系统。软件源快照和编译器由使用方提供。直接依赖清单没有封存整个操作系统，也不保证跨环境二进制相同。发行时仍需复核编解码器许可、适用授权以及平台部署条件。

## 跨系统测试

[客户端](../benchmarks/c-api/p171_plugins.c)从带空格的目录装载[独立 AV1 编码测试模块](../benchmarks/c-api/p171_fixture.c)及相邻依赖。依赖缺失时确认四次报错 11/6000，三轮卸载和重新加载保持已有编码会话有效，四次 AVIF 解码检查内置后端。Windows 使用绝对路径装载时从 DLL 所在目录解析相邻依赖。macOS 和 Linux 的测试模块分别通过 `@loader_path` 和 `$ORIGIN` 解析依赖。

[原版 heif-info 与像素客户端](../benchmarks/c-api/p161_native.sh)分别检查 HEIC、AVIF 和 Grid 的主图与盒结构。[后端选择与插件测试](../benchmarks/c-api/p171_native.sh)另核对 libde265 1280×854 的 `9563ad71245621e0` 与 dav1d 800×533 的 `fa6ee36f0fba9dfd`，不存在的后端返回退出码 2，使用 dav1d 读取 HEIC 返回 1。Windows UCRT64 与 macOS ARM64 的[首轮验证](https://github.com/lgdu/libheif-rs/actions/runs/52122865570)通过。该范围仅覆盖指定模块及客户端，未覆盖任意第三方插件组合。

## 开发包与应用交叉复核

[最终原生客户端](https://github.com/lgdu/libheif-rs/actions/runs/52125716757)在 macOS 26 ARM64 和 Windows 2025 UCRT64 通过。[Linux 两种架构](https://github.com/lgdu/libheif-rs/actions/runs/52125716394)均按上文核对依赖并执行相同的独立模块和解码器选择测试。两个架构在各自的工作区中使用新的 Cargo 构建目录复编，重建的动态库与对应归档逐字节相同。x86-64 额外用 [P16 的应用与固定输入](p161.zh-CN.md)更换动态库，逐进程验证实际加载路径。

在[同版本写入测试](../benchmarks/c-api/p161_write.py)中，默认模式继续要求原版和 Rust 的文件、两端回读的像素逐字节一致。使用打包的 3.8.2 头文件构建时，可另跑以下对照。仅 libvips 生成的 AVIF 容许码流不同，两款应用的像素摘要仍须一致。[结果](p17/sdk-write.csv)同时记录原版和开发包的字节数、文件摘要以及两个应用各自的输出摘要。

```sh
python3 benchmarks/c-api/p161_write.py --original "$ORIGINAL_DIR" --rust "$SDK/lib" \
  --sdk-comparison --grid "$HEIC_DATA/heic-rs/tests/fixtures/checker-1024.heic" \
  --output "$WORK/sdk-write.csv"
```
