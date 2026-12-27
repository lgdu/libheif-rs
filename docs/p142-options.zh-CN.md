# P14.2　构建开关和运行时配置复核

在 Linux x86-64 上用 libheif 1.23.7 复核 [34 项配置](p142-options.csv)。表中的 `source` 与兼容矩阵的「上游位置」相同。结果包括实际生效、未使用、主动报错和缺少入口。测到差异的项目不能计入兼容通过数。

## 20 个构建开关

用 CMake 3.31.10 和 Unix Makefiles 生成各自独立的构建目录。核对编译标志、链接命令、安装规则和 Cargo 命令。仅在 CMake 明确报告传入变量未使用时记作 `unused`。这一轮没有重新构建整套库。四个模块另查验 [P13.3 已安装产物](p13-presets.csv)的 `plugin_info` 导出。

| Rust 侧观察 | 数量 | 开关和对照范围 |
|---|---:|---|
| 只控制模块 | 4 | `WITH_LIBDE265`、`WITH_X265`、`WITH_DAV1D`、`WITH_AOM_ENCODER`。启用插件加载并指定对应的 `_PLUGIN=ON` 后，切换选项会增删该模块的安装规则。Rust 核心的 Cargo 参数保持不变。关闭插件加载时 Rust 报告未使用这些变量，原版仍可按开关选择内建后端。 |
| 两侧命令一致 | 1 | 开启 `WITH_GEOTIFF` 后，两侧的 heifio 都定义 `HAVE_GEOTIFF=1`，heif-enc 都链接 GeoTIFF。关闭后都不定义。未验证实际 TIFF 元数据输出。 |
| 依赖当前项目目录 | 1 | 两侧都读取 `WITH_LIBPNG_INTERNAL`。指定 ON 时都因缺少 `third-party/libpng/build/dist/include` 在生成阶段失败。原版按上游根目录查找，Rust 按自身根目录查找，即使显式传入 `LIBHEIF_SOURCE` 也如此。 |
| 主动拒绝 | 1 | `WITH_FUZZERS=ON` 时 Rust 在配置阶段明确报错。原版生成对应目标。未构建或运行这些目标。 |
| 报告未使用 | 12 | SharpYUV 的两个开关、GDK Pixbuf、符号可见性、多线程、图块并行、文档、覆盖率和四个 `FUZZING_*` 变量。后四项在主选项关闭时检查。原版另核对 C 编译器赋值、C++ 编译器与两类选项的生成规则。 |
| 平台未验 | 1 | `BUILD_FRAMEWORK` 在 Rust 的 Linux 配置中未使用。未测试 Apple Framework 构建。 |

原版在显式选择内置目录时生成 SharpYUV 的宏和静态链接路径，本轮未验证该静态库能否链接。原版尝试查找 GDK Pixbuf 开发包与 Doxygen，当前环境缺失。开启覆盖率后原版因缺少 LCOV 停止配置。Rust 忽略相关开关只说明无法通过这些同名参数控制行为。例如 Rust 仍可在运行时选择多线程。

## 运行时实测

- 同一个 C++ 程序分别加载原版和 Rust 共享库。对 `LIBHEIF_SECURITY_LIMITS` 依次测试未设置、空串、`off`、`OFF`、`Off`、`0`、带一个尾空格的 `off` 和 `on`。只有 `off`、`OFF` 令新上下文采用禁用表。逐字段比较 v4 的版本、17 项限制与父指针，两个提供方一致。初始上下文不随环境更改，显式重设为全局限制后各字段恢复。测试只读取新建上下文并重设限制，未将关闭限制用于解码。Rust 核心的独立上限仍然生效。
- 用同一个已安装的 SVT-AV1 2.3.0 模块，两个提供方都通过 Linux 的冒号分隔路径发现插件，空目录和分号分隔路径都没有发现。双方列出的 9 个参数均无 `chroma`，与上游停用分支一致。Rust 的 CMake 在指定 Windows 目标时主动拒绝跨平台配置，未验证 Windows 原生插件搜索。Windows 矩阵项独立保留。
- 实验版上游用 `heif_tiled_image_parameters` 的 11 个字段生成两张 AV1 分块图。分别核对写入前的几何查询、写出后的 `ispe` 和 `tilC`。参数版本为 1，盒版本为 0。128×64 主图采用 64×64 图块、40 位偏移、24 位长度及顺序标记。96×192 主图采用 96×96 图块、48 位偏移、32 位长度及两个大小为 1 的额外维度。两者的压缩 FourCC 都由输入的 `test` 改为 `av01`。将第二个额外维度改为 0 后，原版返回 `3/0`。未测试多切片体数据。原版稳定构建和 Rust 均不导出实验写入函数，稳定客户端的读取差异另见[实验接口表](p142-experimental.csv)。

## 复现

[比较脚本](../benchmarks/c-api/p142_options.py)要求本地有上游源码、稳定版与实验版安装目录、启用插件发现的两个提供方、已安装模块和相应开发依赖。测试两个[小型客户端](../benchmarks/c-api/p142_options.cc)时核对动态链接器实际加载的路径。配置探针禁用了无关的 WebP 前端查找。环境需能找到各插件依赖和 TIFF。GeoTIFF 实测采用 Debian 13 的 `libgeotiff-dev` 1.7.4-1，其解包后的 `usr` 目录可用 `CMAKE_PREFIX_PATH` 指定。只在本次进程设置动态库与插件路径。

```sh
python3 benchmarks/c-api/p142_options.py \
  --source target/libheif-bench/libheif-1.23.7 --prefix target/libheif-bench/install \
  --original target/p129/oracle/libheif/libheif.so.1 --experimental target/p1024/extra \
  --rust target/p142/installed/libheif.so.1 --installed target/p133/prefix/lib/libheif \
  --svt target/p142/stage/lib/libheif/libheif-svtenc.so --check docs/p142-options.csv
```

不同主机的可用依赖与模块版本可能改变报告。可将 `--check` 换成 `--output`，保存待复核的新表。
