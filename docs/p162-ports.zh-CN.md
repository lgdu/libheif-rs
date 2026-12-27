# P16.2　公开接口的独立 Rust 用例

[逐项对照](p16/ports.csv) · [分支与参数](p16/port-details.csv) · [逐编码器复测](p16/mixed-encoders.csv) · [运行器](../benchmarks/c-api/p162/ports.py) · [总矩阵](compatibility/test-cases.csv)

libheif 1.23.7 的 40 套程序中，P15 有 96 项尚未移植、46 项仅部分移植。这 142 个用例现在都有独立命名的 Rust 测试，Linux x86-64 上用同一个测试程序更换动态库，原版和 Rust 各通过 142 项。另用 8 个编码器分别重复同一项混合尺寸测试，两端各通过 8 次。这 8 次不增加用例总数。

| 统计对象 | P15 | P16.2 |
|---|---:|---:|
| 公开接口和工具用例 | 161 / 303 | 303 / 303 |
| 依赖原版内部接口的用例 | 243 / 243 | 243 / 243 |
| 有独立 Rust 测试的活跃用例 | 404 / 546 | 546 / 546 |
| 活跃用例均有移植的 CTest 目标 | 86 / 126 | 126 / 126 |

此次复跑新增的 142 项。其余独立移植沿用此前的验证记录，P15 的[上游程序直测](p15/cases.csv)和[分支执行记录](p15/sections.csv)仍单独保留。上游 `encode.cc` 两条 `#if 0` 声明保持停用。统计单位为 Catch2 用例，未将每个生成器取值、条件分支、平台和插件组合都计为已经独立移植。

## 测试范围

| Rust 文件 | 用例 | 主要检查 |
|---|---:|---|
| [read.rs](../benchmarks/c-api/p162/read.rs) | 40 | 位深、Alpha、裁剪、Grid 并行读取、变换和精简头 |
| [tile.rs](../benchmarks/c-api/p162/tile.rs) | 25 | 叠加图偏移、变换工作量、主图与 Alpha 分块及旋转 |
| [io.rs](../benchmarks/c-api/p162/io.rs) | 26 | 导入像素、方向、Exif、C++ 颜色配置、实体组及文件写出 |
| [sequence.rs](../benchmarks/c-api/p162/sequence.rs) | 18 | 时间、样本、延迟、无输出、循环、位深和帧尺寸 |
| [encode.rs](../benchmarks/c-api/p162/encode.rs) | 13 | 编码句柄、平面布局、HEVC 位深、Grid 编码 |
| [items.rs](../benchmarks/c-api/p162/items.rs) | 10 | 项目类型、属性关联与读写 |
| [properties.rs](../benchmarks/c-api/p162/properties.rs) | 10 | 区域、TAI、文本和 OMAF |

Rust 负责用例流程和期望值。122 项通过 C 接口执行，其中一项需显式加载 JPEG 2000 编解码模块。其余 20 项有明确的 C++ 依赖。

- 12 项 PNG 和 TIFF 导入复用上游 heifio，通过两端的图像接口检查导入结果。
- 7 项 Exif 辅助函数只执行上游 heifio 逻辑，两次运行使用相同的辅助库。这部分没有独立 Rust Exif 实现的验证结论。
- 1 项通过上游 C++ 包装器复制 NCLX 配置，再由 Rust 核对矩阵系数。

[测试数据生成器](../benchmarks/c-api/p162/fixture.py)核对固定版本的测试源码后，提取构造数据和模拟解码器所需的代码。运行器不链接上游 Catch2 测试。上游测试采用 [MIT 许可](../benchmarks/c-api/p162/NOTICE)，生成代码和样本留在本地工作目录。

## 分支与参数

新增测试中有 11 个用例包含上游 Catch2 的分支或生成器。[分支记录](p16/port-details.csv)逐条列出 22 个 `SECTION` 和 6 个 `GENERATE`。每组断言通过后 Rust 才写入源代码行号和参数。运行器从原始源码核对相应范围，并比较两个动态库的记录，要求每端共 43 组。以前已经移植的两个同位深序列分支不在此次统计内。

| 断言范围 | 上游分支或生成器 | 每端参数组 |
|---|---:|---:|
| HEVC 位深、编码平面、混合位深序列 | 14 | 16 |
| 叠加图的位深与变换 | 8 | 8 |
| JPEG 2000 共享输入的三种派生类型 | 1 | 3 |
| 两份精简头尺寸及四份样本的三种资源限制 | 4 | 14 |
| 叠加图的严格与非严格读取 | 1 | 2 |

这里按用例中的执行路径计数。普通循环、按已安装编码器选择的路径、同一条件下的不同第三方依赖版本仍单独考虑。例如 `encode_handle_queries` 对当前可用且接受输入的编码器逐个检查，至少要求三个成功进入检查。下面八个编码器的独立复测仅针对帧尺寸恢复。

## 逐编码器复核

上游 [sequence_mixed_frame_size.cc](https://github.com/strukturag/libheif/blob/v1.23.7/tests/sequence_mixed_frame_size.cc#L70) 会跳过找不到的编码器。默认加载 x265 和 aom 时两端均通过。逐个指定描述符后发现 x264 和 rav1e 的差异，另外六个编码器保持通过。

| 编码器 | 原版 | Rust 首轮 | 修复和复核 |
|---|---|---|---|
| x264 | 通过 | 首帧返回 4.0 | 接入 AVC 序列插件，收集 SPS、PPS，首个图像前的 SEI 随首帧写入。再核对 avcC 的尺寸、位深、采样和逐行标记。 |
| rav1e | 通过 | 排空返回 8.0 | 按完整时间单元收包。仅对 rav1e 适配器的特定终止返回值，在帧号一一对应且无缺帧时接受结果，避免二次排空。 |
| x265、kvazaar、uvg266、vvenc、aom、svt | 通过 | 通过 | 各自通过同一组错误恢复断言。 |

每次先写一帧 128 × 64，再拒绝 64 × 64、128 × 128、64 × 128，核对错误码及首帧尺寸提示，最后恢复正确尺寸并排空。x264 和 rav1e 另做文件写出。FFprobe 检出两帧，每帧 1,000 个媒体时间单位，首帧为同步帧。FFmpeg 7.1.5 解码为 8 位 YUV 4:2:0 后，四个文件的每帧 12,288 个可见采样均等于原始灰值 128。该输入用于检验恢复、封装和解码，两个相同灰帧无法验证重排顺序。

## 复跑

复跑使用 Linux x86-64、Python 3.10 以上、Rust 1.85.0、bindgen CLI 0.71.1、libclang、C++20、PNG、TIFF、zlib、FFmpeg 和 FFprobe。运行器直接调用 `rustc --test`，不依赖工作区中的 Rust 测试二进制。绑定自动生成到工作目录。

- `UPSTREAM_SOURCE` 指向解压后的 1.23.7 源码目录，保留其中的 `tests/data`。原始发布归档默认在 `target/libheif-bench/libheif-1.23.7.tar.gz`，可用 `--archive` 指定其他位置。运行器校验发布包 SHA-256 和测试源文件。
- `UPSTREAM_PREFIX` 下需要 `include/libheif` 和 `lib/libheif.so`。原版和 Rust 分别提供 `UPSTREAM_SO`、`RUST_SO`，均应兼容 `libheif.so.1`。此轮原版内置 libde265、dav1d、x265、aom 和非压缩图像，启用插件加载。Rust C 库使用 `header-compression,bundled-plugins`。位深用例要求编码器接受 8 位和 10 位输入。
- `HEIFIO_ARCHIVE` 指向原版构建树中的 `heifio/libheifio.a`。配置上游时启用 `-DWITH_UNCOMPRESSED_CODEC=ON`，并启用 `-DWITH_EXAMPLES=ON` 或 `-DBUILD_TESTING=ON`，确保安装 PNG 和 TIFF 开发包后用 `cmake --build "$UPSTREAM_BUILD" --target heifio` 构建。若依赖安装在非默认目录，请设置 `CPLUS_INCLUDE_PATH`、`LIBRARY_PATH` 和 `LD_LIBRARY_PATH`。
- `PLUGIN_DIR` 指向可信的[原版模块](../benchmarks/c-api/p142_modules.py)目录，至少要有 OpenJPEG 编解码、x264、kvazaar、uvg266、vvenc、rav1e、SVT-AV1。缺少指定的编码器时复测会失败。

```bash
python3 -B benchmarks/c-api/p162/ports.py \
  --source "$UPSTREAM_SOURCE" --prefix "$UPSTREAM_PREFIX" \
  --original "$UPSTREAM_SO" --rust "$RUST_SO" \
  --modules "$PLUGIN_DIR" --heifio "$HEIFIO_ARCHIVE" \
  --work target/p162-rerun --check
python3 -B -m unittest discover -s tools/compatibility
```

每次指定未创建的工作目录。运行器用 `ldd` 核对提供方，默认关闭插件自动搜索，为每个测试创建独立进程和目录，单项上限 90 秒。成功要求精确命中一个测试且无忽略项。工作目录保留每次执行的日志、三份 CSV 和两个编码器的四份导出文件及 FFprobe 记录。`--check` 会逐字节核对三份 CSV。
