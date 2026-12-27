# P16.2 分层 AV1、金字塔与实验分块

本轮对照使用 Linux x86-64、libheif 1.23.7 和 dav1d 1.5.1。下文把普通 C 接口、可选实验接口和 Rust 的显式选层分开统计。

## 互读结果

同一份 [C++ 客户端](../benchmarks/c-api/p162_layers.cc) 使用上游头文件编译一次，切换动态库读回每份文件。比较按行取出的 8 位 Y、Cb、Cr 三个平面，忽略分配器的行尾填充。[39 份结果](p16/layers.csv) 记录写入端、文件大小、平面字节数和摘要。每一行比较两端读取**同一个文件**的结果。

| 场景 | 样本 | 结果 |
| --- | ---: | --- |
| AV1 / HEVC 单项分块 `tili` | 32 | 两端各写 16 份，布局、取块结果和整图解码的错误码一致 |
| AV1 / HEVC 三层独立图 `pymd` | 4 | 两端各写 2 份，层序、图像 ID、倍率、行列数和像素一致 |
| AV1 / HEVC 两层 Grid 金字塔 | 2 | Rust 写，两端读。1×1 和 2×2 层像素一致 |
| libavif 的 `pyramid_pymd.avif` | 1 | 两端都读出 128、256 和 512 三层，像素一致 |

Grid 金字塔只计单向写入。上游 1.23.7 实验构建在这个用例的写入过程中收到 SIGFPE，未生成文件，自动对照跳过该方向。独立图金字塔和分块仍做双向写入。

## C 接口与封装范围

默认构建保留 466 个稳定符号。[稳定客户端复测](p16/layers-stable.csv) 中，原版默认构建读实验分块返回 `2/2000`，原版实验构建与 Rust 默认构建都能用稳定的取块接口读出两个 64×64 图块，亮度和分别是 204800 与 532480。

Cargo 的 `experimental-images` 或 CMake 的 `WITH_EXPERIMENTAL_IMAGE_API=ON` 额外导出下面 4 个上游实验函数。CMake 安装的动态库实测共 470 个符号。CMake 在开启时安装 `libheif/heif_experimental.h`。客户端需定义 `HEIF_ENABLE_EXPERIMENTAL_FEATURES=1` 并包含该头文件。该选项独立于命令行工具的 `ENABLE_EXPERIMENTAL_FEATURES`。

- `heif_context_add_tiled_image` 创建单项分块，后续使用 `heif_context_add_image_tile` 填块。
- `heif_context_add_pyramid_entity_group` 建立分辨率分组。
- `heif_context_get_pyramid_entity_group_info` 读取各层信息，调用 `heif_pyramid_layer_info_release` 释放返回的数组。

**分块**采用不带透明度的二维 AV1 或 HEVC 独立图块。Rust 的 `ImageIndex::tiled_layout` 读取布局，`tiled_item` 按存储坐标返回一块的编码数据。读取支持 `tilC` v0 嵌套模板和 v1 外置配置。连续数据区直接借用，分散数据区须先合并。每项最多 256 MiB、最多 4096² 块，仍受调用方的资源上限约束。按需检查目标块在数据区内的位置，无须先解码所有图块。图块没有独立的项目 ID。整图解码和原版实验构建一样返回 `4/0`。

`mux_tiled` 复用配置、尺寸相同的单图码流，写 v0 模板和行优先偏移表。C 写入限单张分块主图，宽高各不超过 65535，每轴最多 256 块、合计最多 999 块。每块须有完整尺寸且无单独裁剪。对照使用 123×119 画布、64×64 图块，按 3、0、2、1、3 的顺序随机读取并复读。覆盖 32、40、48、64 位偏移与 24、32 位长度，40 位偏移组顺序提交，其他组乱序提交。顺序省略长度和 64 位长度只在 Rust 测试中验证。多维、异构图块、辅助透明图和其他编码格式未覆盖。

**金字塔**通过 `ImageIndex::pyramids` 枚举。用 `select_pyramid_layer` 按显示宽高选择同时满足两个下限的最小层，超过最大分辨率时选最大层。`ImageCollection::write_pyramid` 可以从同一编码格式的独立图创建一组，C 写入还支持同组全部为 Grid。每组最多 64 层，按显示宽度排序，校验高度顺序。保留原图 ID，较小层以 `base` 引用最大层。可在同一集合中写入不重叠的多组。

## AV1 空间层

`ImageIndex::av1_layers` 解析可选 `a1lx`，`LayerIndex::checked` 在完整码流上检查每段的 OBU 边界和空间层号。`av1::index_layers` 为已有分层码流写入索引，保持图像负载不变。它不负责从单层图片生成多层码流。Xiph 的两份 Tiger 样本使用累计结束位置。标准长度解释失败时，只有在校正后每段恰好包含所声明的空间帧时才接受累计位置。

`heif_avif::decode_indexed_layer` 需要调用方指定项目 ID、层号、操作点和该层尺寸。先校验完整项目，再将选定层为止的前缀送给 dav1d，核对实际空间层与输出尺寸。文件中已有的选择约束仍有效。此接口返回单个编码项的原生平面，Grid 子块与 Alpha 需分别指定，不自动拼图或合成。

[官方样本逐层结果](p16/layers-av1.csv) 涵盖 9 个文件、14 个编码项、29 层。独立的 [C 参照程序](../benchmarks/avif-gain/layers.c) 给单线程 dav1d 送入完整码流并启用 `all_layers=1`，不读取 `a1lx`。Rust 测试使用参照帧的操作点和尺寸，以双线程解码选定前缀。29 层的 8 位原生平面逐字节一致，包括 Apple 的 4 个 Grid 子块、Xiph 的胶片颗粒与三种分辨率、libavif 的单色 Alpha。另对官方金字塔请求边长 127、129、257、1024，依次选中 128、256、512、512。该对照检验容器取层与解码器调用，两边共用 dav1d。

## 复现

在仓库根目录执行。预先准备 libheif 1.23.7 源码、默认安装目录、启用实验功能的安装目录，分别设为 `LIBHEIF_SOURCE`、`STABLE`、`EXPERIMENTAL`。`OFFICIAL` 指向包含 `libavif` 与 `av1-avif` 的官方样本根目录。动态链接器及 pkg-config 需能找到编解码依赖。

```sh
cargo test --locked -p heif-core --test pair --test items -p heif-avif --test av1_items
cmake -S . -B target/layers -DWITH_EXAMPLES=OFF \
  -DLIBHEIF_SOURCE="$LIBHEIF_SOURCE" -DWITH_EXPERIMENTAL_IMAGE_API=ON
cmake --build target/layers
cmake --install target/layers --prefix "$PWD/target/layers-install"
python3 benchmarks/c-api/p162_layers.py --prefix "$EXPERIMENTAL" \
  --rust target/layers-install/lib/libheif.so.1 --official "$OFFICIAL" \
  --output target/layers.csv
cmake -S . -B target/layers-stable -DWITH_EXAMPLES=OFF -DLIBHEIF_SOURCE="$LIBHEIF_SOURCE"
cmake --build target/layers-stable
python3 benchmarks/c-api/p142_experimental.py --prefix "$STABLE" \
  --experimental "$EXPERIMENTAL" --rust target/layers-stable/provider/libheif.so.1 \
  --output target/layers-stable.csv
cc -std=c11 benchmarks/avif-gain/layers.c $(pkg-config --cflags --libs dav1d) \
  -o target/dav1d-layers
cargo run --locked --manifest-path benchmarks/avif-gain/Cargo.toml --bin layers-rust \
  -- target/dav1d-layers "$OFFICIAL" > target/layers-av1.csv
```
