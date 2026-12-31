# P12　libheif C ABI、插件与语言绑定

在 Linux x86-64 与 ARM64 上，使用 **libheif 1.23.7 原版头文件**分别编译、链接 C 和 C++ 客户端，通过进程级动态库搜索路径切换到 Rust 实现。`heif-capi` 已导出 **466 / 466** 个符号。HEIC 和 AVIF 静图与独立封面可读出单色、原生平面、独立 Alpha 和交错 RGB/RGBA，覆盖 8/10/12 位。C 和 C++ 客户端还可编码 HEIC、AVIF 并写到文件或回调流。[P12.8](#p128-区域操作显示属性和容器品牌)增加裁剪、提取、静态 HDR 与品牌配置。P12.9 至 P12.12 补充动画、注释、非压缩图像、插件和语言绑定。导出表已齐，仍有部分行为和平台未经验证。请把试验库放在独立目录，避免覆盖系统安装。

[P13 原生 Linux 验收](release.zh-CN.md)给出了两种架构的实测范围、浮点舍入约定及可选插件开关。以下 P12 表格保留原测环境。

## 构建并运行

只构建 Rust 库需要 Rust 1.85 或更新版本、C/C++ 工具链、pkg-config、dav1d、libde265、libaom 和 x265 开发包。库直接使用 Rust 的容器和像素实现以及这四个编解码器，无需链接原版 libheif。以下命令假定使用默认 Cargo 目标目录。

```sh
cargo build --locked --release -p heif-capi
mkdir -p target/c-api/rust
install -m755 target/release/libheif.so target/c-api/rust/libheif.so.1
ln -sfn libheif.so.1 target/c-api/rust/libheif.so
```

双库对照还需要 Linux x86-64 或 ARM64、GCC、binutils、CMake、OpenSSL 开发包、Python 3.10+、[固定的 libclang](../tools/compatibility/requirements.txt) 和 [原版构建依赖](../benchmarks/libheif/build.sh)。在仓库根目录运行以下命令。`check.sh` 会自行构建 Rust 库并设置文件名。

```sh
bash benchmarks/libheif/build.sh
python3 -m pip install --no-deps --require-hashes --target target/compat-tools \
    -r tools/compatibility/requirements.txt
export PYTHONPATH="$PWD/target/compat-tools"
bash benchmarks/c-api/check.sh
cargo test --locked -p heif-capi
```

例如，要用未改动的 C 可执行文件读取原版仓库的双图示例，下面两次命令应给出相同的 ID、错误码和像素摘要。

```sh
sample=target/libheif-bench/libheif-1.23.7/examples/example.heic
LD_LIBRARY_PATH="$PWD/target/libheif-bench/install/lib" target/c-api/contract "$sample"
LD_LIBRARY_PATH="$PWD/target/c-api/rust" target/c-api/contract "$sample"
```

## P12.0　ABI 基线

| 验证对象 | 数量 | 验证方法 |
|---|---:|---|
| [原版动态符号](c-abi-symbols.csv) | 466 | 465 个函数、1 个数据对象。逐项核对 ELF 类型、绑定、可见性、对象大小及头文件声明 |
| [单列声明](c-abi-excluded.csv) | 21 | 17 项扩展声明与 4 个实验函数未进入稳定导出分母 |
| [C 类型及布局](c-abi-layout.csv) | 673 | 35 个完整结构、15 个不透明指针、5 个别名、204 个字段、55 个回调、38 个枚举与 321 个常量 |
| [Rust 导出](c-abi-rust.csv) | 466 | 465 个函数和只读数据 `heif_error_success`。25 份 C 客户端和 6 份 C++ 客户端合计直接引用全部 466 项 |
| [Rust 共享结构](../crates/heif-capi/src/layout.rs) | 35 | 核对结构大小、对齐、字段和回调槽位偏移。嵌套的插件表按版本前缀核对，编码器的序列回调尾部只做布局检查。布局测试还包括分量、相机、实体组、序列和非压缩图像参数 |

[探针](../benchmarks/c-api/abi.py)用 libclang 读取已安装的头文件，生成 C 断言并用 GCC 编译，另检查 84 个公开宏在原版头文件中的可见性。对每个符号强制产生动态引用，检查 SONAME、实际装载地址所属文件的设备号和 inode。表中的函数签名来自原版头文件，ELF 只提供名称和类型等信息。Rust 的实际调用约定与行为还需真实 C 调用核验。版本查询返回目标 ABI 版本 1.23.7，不能用版本号推断 466 个入口都已可用。

[公开接口矩阵](compatibility/api.csv)记录 466 项稳定符号各自通过验证的范围。[P13 发布复核](p13-final.zh-CN.md)补齐[最后 209 项](p13-final-review.csv)的颜色、区域、编码、图像关系、上下文和元数据等对照。见[实际调用](p13-final-calls.csv)与[双架构结果](p13-final.csv)。[P13.4 复核表](c-review.csv)保留原始结论。[P13.9](p139-plugins.zh-CN.md)覆盖独立外置插件和[单独蒙版读写](p13-mask.csv)。[P13.10](p1310-boundaries.zh-CN.md)覆盖非压缩传感器表、解码排空和 1,024 个变长元数据样本。[P13.5](p135-review.zh-CN.md)列出 123 个函数的[源码位置和复核范围](p135-review.csv)、[双侧调用](p135-calls.csv)及[双平台汇总](p13-interfaces.csv)。尚未覆盖所有参数、错误、后端和生命周期组合。21 项实验及扩展声明在分母外。

## P12.1　所有权和行为

- [C 客户端](../benchmarks/c-api/client.c)先取得主图句柄并释放上下文，再解码并释放句柄，最后读取图像。应用需为每个对象调用对应的释放函数，跨库分配与释放不能混用。
- 文件输入读入本库所有的缓冲区。`heif_context_read_from_memory` 复制输入。`heif_context_read_from_memory_without_copy` 借用调用方内存，必须保持可读且不可修改，直到上下文和最后一个引用该输入的句柄都已释放。解码后的图像独立持有像素。
- 使用 `heif_colorspace_RGB` 和 `heif_chroma_interleaved_RGB` 或 `heif_chroma_interleaved_RGBA`。读取 `heif_channel_interleaved`，每行按返回的 stride 前进。只读指针随 `heif_image_release` 失效。比较可见行的 SHA-256，不比较行尾填充。
- [契约程序](../benchmarks/c-api/contract.c)验证嵌套初始化、两张可见图片的枚举、非主图解码、无 Alpha 输入扩展为 RGBA、缺失通道与 9 条错误路径。[对照记录](c-contract.csv)包含 144 组版本 0–11 的选项复制。覆盖每个声明字段，复制指针本身，保留目标版本。
- `heif_context_get_image_handle` 按 ID 访问已支持的可见图和隐藏图像项。顶层列表仍排除隐藏项与关联子图。输入错误可能在读取阶段提前报告。普通错误使用静态 C 字符串，警告消息由图像持有，调用方均无需释放。跨库对照以失败阶段、主码、子码为准。

## P12.1　交错 8 位基线

[357 份 C 客户端对照](c-read.csv)使用同一份可执行文件，各样本独立进程运行，启动时检查实际库路径。核对 ID、显示尺寸、ispe 尺寸、位深、透明与预乘标记、输出尺寸及可见像素。HEIC 集合中的 `av1-image.avif` 使用统一入口自动选择 AV1。在旧 HEIC 专用回归中该对照文件只被原版接受。

| 集合 | 信息与像素一致 | 双方拒读 | 仅 Rust 成功 | 仅原版成功 |
|---|---:|---:|---:|---:|
| 106 份 HEIC 集合 | 103 | 3 | 0 | 0 |
| 251 份官方 AVIF | 247 | 3 | 1 | 0 |
| 合计 | 350 | 6 | 1 | 0 |

350 份共同成功的样本中有 144 份 10/12 位源、43 份带 Alpha。此表只检查 8 位输出。两份 10 位 AVIF 另需按原版选择矩阵系数，分别是 BT.2020 的矩阵 10 与 Display P3 的矩阵 12。沿用已验证的宽字系数，仅在 AVIF 专用转换中启用。

| 差异 | 原版 | Rust |
|---|---|---|
| `broken-truncated.heic` | 解码时 2/100 | 读取时 2/100，提前检查数据范围 |
| `quebec_3layer_op2.avif` | 解码时 6/1000 | 可解码，缺少原版输出供比较 |

其余五份双方拒读的输入，阶段和错误码一致。另用 [36 份合成透明图](c-read-alpha.csv)覆盖 HEIC/AVIF、SDR/PQ/HLG、8/10/12 位 Alpha 与预乘/非预乘。共同核对 18 份预乘与 18 份非预乘的标记和 RGBA8 像素。这些样本单独计数。

## P12.2　平面和宽字输出

使用同一个 [client.c](../benchmarks/c-api/client.c) 编译出的程序。两次运行只更换库目录和预期库路径。下例对同一张图读取原生平面、按源配置透传的平面和小端宽字 RGBA。

```sh
for dir in target/libheif-bench/install/lib target/c-api/rust; do
    for mode in native passthrough rgba-le; do
        LD_LIBRARY_PATH="$PWD/$dir" target/c-api/client \
            "$PWD/$dir/libheif.so.1" "$sample" borrow "$mode"
    done
done
```

- 获取原生布局时，给 `heif_decode_image` 传 `heif_colorspace_undefined` 和 `heif_chroma_undefined`。从返回图像读取实际格式。`heif_image_handle_get_preferred_decoding_colorspace` 查询的是建议值。350 份中有 19 份建议值与实际布局不同，涉及矩阵 0、裁剪后色度采样变化和 av1C 标注差异。两库的建议值也单独对照。
- 用 `heif_image_has_channel` 检查通道，逐平面读取宽、高、字节步长和位深。YUV 有 Y、Cb、Cr，单色只需 Y，透明图可能另有 Alpha。10/12 位平面样本以本机字节序保存在 16 位字的低位。色度尺寸不能套用 Y 的宽高。跨行必须用 `heif_image_get_plane_readonly` 返回的字节步长。
- 宽字使用 `heif_colorspace_RGB`，配合 `heif_chroma_interleaved_RRGGBB_BE`、`RRGGBB_LE`、`RRGGBBAA_BE` 或 `RRGGBBAA_LE`（后者省略相同前缀）。读取 `heif_channel_interleaved`。`heif_image_get_bits_per_pixel` 为 48 或 64，`heif_image_get_bits_per_pixel_range` 为每个分量的有效位数。大小端对每个 16 位分量生效，通道顺序不变。
- 对照程序逐行计算可见字节的 SHA-256，逐通道比较布局、有效精度和像素，忽略填充差异。还检查透明与预乘标记。对含 Alpha 的 8 位 4:4:4 输入，宽字 RGB 去掉 Alpha 时需按原版先扩展 YUV 再转换，不能直接从 RGBA 结果删去第四个通道。

[公开样本逐项结果](c-planes.csv)保留 357 份输入。共同解码成功的 350 份均通过以下九项，共 **3,150 / 3,150** 组。6 份双方拒读和 1 份仅 Rust 成功的输入与 8 位基线相同。它们仍执行其余八种请求，原版无法给出源布局的显式请求标记为 `no-source`。另有 [36 份透明图](c-planes-alpha.csv)的 324 组独立对照。

| 请求 | 核对结果 |
|---|---|
| `native` | 4:2:0、4:2:2、4:4:4 各 167、25、108 份，单色 47 份，平面 RGB 3 份。8/10/12 位各 206、105、39 份，含 Alpha 43 份 |
| `passthrough` | 沿用源 NCLX。153 份与本库自己的默认结果有差别，两库对同一请求结果一致 |
| `explicit` | 依据原版透传结果指定颜色空间和采样。350 份均与默认请求的输出相同 |
| `native8` | `convert_hdr_to_8bit` 将 144 份高位深输出降到 8 位。其余 206 份仍为 8 位 |
| `raw` | 忽略裁剪、旋转、镜像后，与默认相比 45 份尺寸改变，另 7 份仅像素改变 |
| `rgb-be`、`rgb-le`、`rgba-be`、`rgba-le` | 四种交错输出各 350 份。每种有效精度 10 位 311 份、12 位 39 份，包括 8 位源扩到 10 位 |

### 选项及边界

[选项程序](../benchmarks/c-api/options.c)在同一进程内复用句柄，也用新上下文独立测试。对照 [7 个输入的 104 项记录](c-options.csv)，逐项比较错误主码与子码、尺寸、位深、可见像素摘要及回调计数。另对三个 NCLX 设置函数各遍历所有 65,536 个输入，检查返回码和回写值。[配置矩阵](compatibility/config.csv)按解码、颜色转换和扩展颜色转换三个结构的 31 个字段分别标记支持范围。

| 版本 | 行为与限制 |
|---|---|
| v1 | 按版本读取结构前缀。`ignore_transformations` 可忽略显示变换。普通编码项不触发进度，主 Grid 在调用线程按块调用 start、progress、end，并原样传递用户指针。主图和独立 Alpha Grid 各自汇报 |
| v2 | `convert_hdr_to_8bit` 控制精度，不能代替 PQ/HLG 色调映射 |
| v3 | `strict_decoding` 区分容器色彩标注与码流信号。HEVC VUI 的保留矩阵测试返回 2/135。警告见 P12.3。任意损坏图块的容错待补 |
| v4 | `decoder_id` 支持 libde265 和 dav1d。首次未知 ID 返回 11/0。同一文档的同一图像在成功解码后跨句柄复用选择，重新读入后重置 |
| v5 | `color_conversion_options` 区分首选算法与强制使用。双线性和最近邻的输出差别已核对。独立默认值与嵌入解码选项的默认值分开处理 |
| v6 | `cancel_decoding` 在下一块开始前查询。收到取消后仍完成该块、上报进度并结束，返回 12/0。v5 忽略取消字段。嵌套和并行回调见 P12.3 |
| v7 | `color_conversion_options_ext` 支持纯色及棋盘背景。宽字 RGB 合成背景，部分 RGB8 路径直接去掉 Alpha，RGBA 保留 Alpha。平面背景及部分强制采样组合尚不支持 |
| v8 | 显式 `output_image_nclx_profile` 优先于透传，只接入部分矩阵和范围组合。静图不受 `ignore_sequence_editlist` 和 `num_library_threads` 影响。独立编码项的 `num_codec_threads` 单独控制解码器，范围 1–64，0 取 Rust 默认单线程。上下文只影响图块调度，组合图的工作线程上限仍为 16。另检查 dav1d 越界值 |
| v9 | `autocorrect_broken_input` 处理 colr 标有限范围、码流实际为全范围的输入，v8 忽略此字段 |
| v10 | `output_image_nclx_profile_passthrough` 可保留源配置。v9 忽略该字段。尚未覆盖完整 ICC 色彩管理与多级派生图组合 |

[强制采样对照](c-filters.csv)从公开集合选取 18 份，每份 32 种组合，包括 YUV 重采样、平面 RGB 和六种交错输出。526 组像素一致。其余 50 组强制 SharpYUV，双方均返回 4/3003，其中 4:2:0 有 18 组，4:2:2 有 32 组。无需实际降采样的成功请求不计作 SharpYUV 实现。


[背景对照](c-background.csv)使用同一组 36 份透明图，每份覆盖两种背景和六种交错格式，432 组一致。宽字 RGB 随背景改变，所有 RGBA 保留透明度。这批合成图的 RGB8 路径直接去掉 Alpha，改变背景无效。另在 `with-alpha-512x512.heic` 上验证了 RGB8 背景生效的路径。

## P12.3　输入回调、资源限制和警告

### 回调流的寿命

`heif_context_read_from_reader` 接收可定位的字节流。v1 通过 `wait_for_file_size` 判断数据是否到达，v2 可以按半开区间请求范围。读回调需要填满缓冲区，短读时应返回非零值。调用方在释放上下文后仍需为存活的句柄保留回调和用户数据，直到所有读取和解码调用结束、最后一个句柄释放。已返回的图像独立拥有像素。

打开时读取 `ftyp`、`meta`（含内嵌 `idat`）与必要的派生图描述。解码时读取选中图像、Alpha 和递归 `dimg` 输入的文件范围，整理成紧凑缓冲区再交给静图路径。同一流的定位和读取串行执行，进入编解码器和进度回调前已释放锁。调用方应允许发起解码的线程调用 reader，避免从读回调重入同一流。紧凑缓冲区上限为 256 MiB。当前不调度预取与范围释放提示，也未提供流式动画播放。

[29 组 reader 用例](c-reader.csv)用同一双图文件核对元数据先到达、追加输入、超时后重试、短读、定位失败、重复读取、非主图与 v2 错误消息释放。两版 reader 各跑 [357 份公开样本](c-stream.csv)，用同一 C 二进制替换动态库。逐份比较尺寸、位深、透明标志、RGB8 可见行 SHA-256、失败阶段和警告码。回调次数、预读字节数与执行顺序可不同。

| 样本 | 像素与属性一致 | 双方拒读 | 仅 Rust 成功 | 仅原版成功 |
|---|---:|---:|---:|---:|
| HEIC 106 份 | 103 | 3 | 0 | 0 |
| AVIF 251 份 | 247 | 3 | 1 | 0 |

`quebec_3layer_op2.avif` 延续内存入口的单边结果。6 份双方拒读中，`truncated_elementary_stream.avif` 的主码和子码现均为 6/1000。`broken-truncated.heic` 在两个流式入口均到解码时才报告 2/100，Rust 内存入口在读取阶段已知输入不足。4 份 AVIF 都在解码成功时报告同样的 2/152 色彩冲突警告。

### 资源限制的范围

[50 组限制对照](c-limits.csv)包括 17 个数值的默认表与禁用表、v0–v5 前缀复制、旧宽度接口、空指针与边界。`heif_context_get_security_limits` 返回上下文持有的可写指针，写入时应独占上下文及关联句柄。已取得的句柄能观察修改。释放上下文后不得再使用该指针。禁用 C 配置不会解除 Rust 解析器本身的上限。

原版 `example.heic` 显示为 1280×854，编码尺寸达 1280×856。限制为显示面积时双方拒绝，放宽至编码面积后成功。下列值均验证了少 1 字节时拒绝、达到边界时成功。

| 逻辑预算 | 最小通过值（字节） |
|---|---:|
| RGB8 单块 | 3,279,375 |
| RGB8 总计 | 8,533,489 |
| 仍持有第一张 RGB8 输出时，再解码一张的总计 | 11,812,864 |
| YUV420 总计，包含色彩转换的 RGB 中间平面 | 6,895,119 |

上下文共享预算，失败回滚，成功后只保留输出的计费，释放图像时归还。该预算只覆盖已接入的输入、平面与部分转换，不能用作进程峰值内存上限。元数据、临时缓冲和编解码器内部内存仍有未计部分。[新增的 46 组边界检查](p134-limits.csv)覆盖 Bayer 和偏振图案、坏点、分量、瓦片、像素字节数、传感器校正与动画表。动画表按上下文计费，见[配置表](compatibility/config.csv)。

### 警告与取消

- [18 组警告](c-warnings.csv)核对原版的数量查询、分页、顺序和消息摘要。插件追加时按主码和子码生成消息，忽略外部消息指针。图像内追加的警告不会转移到另一张输出，容器与码流的色彩冲突则随同一文档内该图像的重复解码累积。仅部分错误码的文本已对齐。
- [180 组进度对照](c-progress.csv)覆盖 HEIC、AVIF、嵌套 Grid、iden 和独立 Alpha。54 组正常，102 组返回取消 12/0，24 组在宽松模式下跳过已取消子项，输出带 12/0 警告。串行逐事件核对，启用线程时核对事件及次数、工作线程进度更新数和输出摘要，不限定线程间顺序。回调及用户数据应可被并发调用。任意损坏子图的恢复仍需单独对照。

## P12.4　图像关系、色彩与元数据读取

在 Linux x86-64 上，将三份新增的 C11 客户端和一份 C++17 客户端分别与 libheif 1.23.7 链接一次。每次对照启动两个独立进程，以 `LD_BIND_NOW=1` 切换动态库，核对实际装载文件的设备号与 inode。C++ 客户端直接包含上游 `heif_cxx.h`。它通过 Reader 打开文件，先释放 Context，再访问主图、缩略图与元数据，释放句柄后读取像素。用原版的内联包装类验证 [C++ 消费端兼容性](compatibility/cpp.csv)，没有单独导出 C++ 类符号。

| 客户端 | 比较内容 | 专项样本 |
|---|---|---|
| [relations.c](../benchmarks/c-api/relations.c) | 缩略图、辅助图、四组过滤位、深度表示和释放。Grid 核对原始和显示坐标、偏移、图块 ID、边界错误与 RGBA8 | [24 组](c-relation-cases.csv)含多缩略图、Apple 增益图、Alpha、四种深度模型、旋转、镜像、裁剪、独立透明图和背景合成 |
| [profiles.c](../benchmarks/c-api/profiles.c) | 分开读取句柄与解码图的 ICC 字节、NCLX 码值及色原坐标、像素宽高比、CLLI、MDCV、AMVE 和 NDWT | [94 组](c-profile-cases.csv)含 prof/rICC 与 NCLX 共存、12 种色原、保留值、透传、显式 BT.2020 和交错 RGB |
| [metadata.c](../benchmarks/c-api/metadata.c) | 逐项读取名称、类型、隐藏标志、引用组、内容、属性和变换顺序。按 cdsc 枚举元数据并核对筛选、类型、大小与内容 | [6 组](c-metadata-cases.csv)含 Exif、XMP、URI、MIME、宽 ID、多段 idat、UUID、描述、语言与 TAI 时钟和时间戳 |
| [consumer.cc](../benchmarks/c-api/consumer.cc) | 上游 C++ 选图、异常、缩略图、配置、元数据、主图 RGB8 和增益图。关联查询借助原版 C 入口 | [72 组 ISO 双图](c-gain-cases.csv)覆盖 HEIC 与 AVIF、SDR/PQ/HLG、8/10/12 位 Alpha、预乘与非预乘、单通道与三通道增益 |

196 组受控输入逐组对照，图块程序在每个库另核对 148 次解码和 64 次背景处理。

**增益图访问方式。** 上游 466 个公开符号中没有独立的增益图合成接口。ISO 21496-1 通过 `heif_context_get_list_of_item_IDs` 查找 `tmap`，检查其 `dimg` 的两个有序目标。第一个关联底图，第二个关联增益图。读取 `tmap` 参数原始字节，再按 ID 取得两张图并分别解码。Apple 增益图按 `auxl` 和 `urn:com:apple:photo:2020:aux:hdrgainmap` 选取。静图集覆盖 15 个 ISO 文件，Apple 路径用受控样本验证。自动选择 HDR 呈现、解释增益参数并合成仍使用 Rust 原生接口。

### 公开样本对照

[逐文件记录](c-catalog.csv)覆盖同一份清单。`read` 是 C 入口的容器读取状态，`native` 为原生平面解码，`cpp` 为 C++ 主图 RGB8 解码。`exact` 需要两端主图成功且所有客户端输出相同。每侧 SHA-256 覆盖各客户端的观察记录，记录内含可见像素和载荷的 FNV-1a 摘要。P12.1 和 P12.2 另按可见行直接计算 SHA-256。

| 集合 | 双方可枚举 | 主图成功且记录一致 | 双方拒读 | 仅 Rust 成功 | 仅原版成功 |
|---|---:|---:|---:|---:|---:|
| HEIC 清单 106 份 | 103 | 103 | 3 | 0 | 0 |
| AVIF 清单 251 份 | 250 | 247 | 3 | 1 | 0 |
| 总计 | 353 | 350 | 6 | 1 | 0 |

在双方可枚举的 353 份输入上逐项比较了 1,011 个项目、3,807 次属性关联和 80 个元数据块。10 份含 11 张缩略图，52 份有辅助图，2 份有深度图，22 份返回多图块布局。主图句柄报告 286 个 NCLX、5 个 ICC 和 62 个无配置。文件可同时属于多个类别。部分子图本身会触发错误，相同拒绝计为相同行为。

- `broken-truncated.heic` 在普通输入中由 Rust 更早报 2/100。原版可先取句柄，解码才失败。回调流入口两端均在解码时报告。
- `truncated_elementary_stream.avif` 双方均在解码时报告 6/1000。其余四份拒读记录一致，含仅有动画轨、没有主图的样本。
- `quebec_3layer_op2.avif` 可由 Rust 解码，固定原版构建报 6/1000，缺少双边像素对照。

### 使用边界

- `heif_image_handle_get_context` 返回需要单独释放的上下文，共享当前文档和限额。在一个上下文中重新打开文件不会替换另一上下文已有的文档。无复制输入及 reader 的寿命必须覆盖这些对象。
- 句柄借出的名称、MIME 和 URI 字符串由文档持有。独立分配的辅助类型、色彩配置、项目内容、引用数组、深度表示与属性对象按原版各自的释放接口归还。图块、缩略图与辅助图需要单独释放。
- 只读层仍限已支持的 HEIC/AVIF 静图和封面。受保护项、外部数据引用、可选压缩元数据的解压、任意嵌套和多维图块组合、部分 C++ 类与关系写入均未覆盖。压缩 MIME 可走原始载荷接口。嵌套 Grid 与独立 Alpha 合并成一块时，带进度回调的组合仍有限制。原版附带的额外测试文件中，部分带大尺寸 `ispe` 和裁剪的输入会提前拒读，`simple_osm_tile_alpha.avif` 未支持。这些文件未计入 357 份清单。


## P12.5　图像创建、编码与写出

### C 与 C++ 客户端的调用顺序

1. 用 `heif_image_create` 建图。对 Y、Cb、Cr 或 RGB 各通道调用 `heif_image_add_plane`，需要限额时用 `heif_image_add_plane_safe`。交错 RGB(A) 只添加 `heif_channel_interleaved`。通过 `heif_image_get_plane2` 取得可写首地址和以字节计的行步长，只填可见部分。图像扩展后重新取得指针，释放后禁止继续使用。
2. 内置 HEVC 和 AV1 编码器分别为 x265 和 libaom。可用 `heif_get_encoder_descriptors` 按格式与名称过滤，然后调用 `heif_context_get_encoder`，也可用 `heif_context_get_encoder_for_format`。描述符和参数表由库持有，用完编码器须调用 `heif_encoder_release`。Rust 还提供 `uncompressed` 与 `mask`。显式选择 `heif_compression_mask` 可写[独立 8 位单色蒙版](../benchmarks/c-api/p139.c)，可用编码器的集合和顺序取决于构建与插件。
3. 用 `heif_encoder_set_lossy_quality` 或 `heif_encoder_set_lossless` 设置编码模式。指定 RGB 无损时还需设置 `chroma=444` 和全范围恒等矩阵 1/13/0，否则色度抽样或矩阵转换可能先损失原始 RGB 精度。已设置预乘标记的输入应由调用者提供预乘后的颜色值。
4. 用 `heif_encoding_options_alloc` 取得 v8 默认值。默认保存 Alpha。颜色、像素宽高比、静态 HDR 和方向在写出时进入对应属性，旋转与镜像在编码补边的裁剪之后应用。输出 NCLX 的指针由调用者持有，只在编码调用期间借用。输入选项为空时，源 NCLX 可进入码流，容器不自动增加 `colr`。显式传入默认选项时则继承源图的 NCLX。ICC 默认优先，双 `colr` 开关允许同时保存 ICC 和 NCLX，抑制 NCLX 开关的优先级更高。
5. `heif_context_encode_image` 在同一新建上下文内可追加同编码格式的独立静图。返回句柄可选，编码成功后可释放源像素和编码器。第一张图默认是主图，`heif_context_set_primary_image` 可以重新选择。每次发布前先验证整个新文件，已有句柄继续持有自己的快照。
6. 用 `heif_context_write_to_file` 写本地文件，或用 `heif_context_write` 配合 v1 `heif_writer`。同步回调一次交付完整文件，数据只在调用期间有效。回调成功可返回空消息。失败时保留调用者提供的错误，失败且消息为空返回 5/2001，版本不符返回 5/2004。文件写出错误返回 9/5000。

[可写图像](../benchmarks/c-api/writable.c)核对补边、扩展、可写与只读视图及限额。[参数查询](../benchmarks/c-api/encoders.c)逐项核对 22 个参数的类型、默认值和约束。[参数实测](../benchmarks/c-api/encode_parameters.c)再把非默认设置传给底层编码器，检查 YUV 与 Alpha 回读摘要。私有前缀支持 `x265:frame-threads`、`pools`、`crf`、`rd`、`sar` 和 `aom:cq-level`、`cpu-used`。不识别的私有选项可先存入实例，实际编码时返回错误。Alpha 使用独立实例，仅继承公开参数。

### 双向互读、画质与大小

[原版 C 客户端](../benchmarks/c-api/encode.c)与[原版 C++ 包装客户端](../benchmarks/c-api/encode.cc)各编译一次，运行时切换 `libheif.so.1`。每个库都用两种语言写文件并对照回调字节，随后用两个库分别解码各份文件。先判同一文件在两个读者上的结果，再用同一个原版解码器比较两个库的编码结果。

- [42 组合成图](c-encode.csv)覆盖 RGB8、RGBA8、8/10 位 YUV 4:2:0，质量 35、75、95 和无损，另含奇数边长、小图、舍弃透明度、多图切换和 90° 旋转。
- [16 组公开图重编码](c-encode-public.csv)来自 8 份 HEIC/AVIF 文件，各输出两种格式。以原版读出的 RGB8 为统一输入，逐份核对解码摘要，质量 75。比较不包括原文件的元数据、缩略图或 HDR 辅助项。
- [30 份色彩与方向文件](c-write-controls.csv)由[独立客户端](../benchmarks/c-api/write_controls.c)生成，覆盖 10/12 位单色、4:2:2、4:4:4，ICC 与 NCLX 组合，PQ、HLG、显示参数和 8 种方向。两个库各写一批，分别自读并交叉回读，按逆变换逐样本核对。另测 100 组方向合成。

基准使用 libheif 1.23.7、x265 4.1 和 libaom 3.12.1。两侧均指定 x265 `preset=fast`、`frame-threads=1`、`pools=none`，libaom `speed=6`、`threads=1`。PSNR 以编码输入为参照，8 位峰值为 255，10 位为 1023，RGB 和原生 YUV 分别按全部颜色样本统计，RGBA 另算 Alpha。无损组要求输入与回读完全相等。下表按每组中每份文件只计一次汇总。

| 输入 | 输出 | 组数 | 原版总字节 | Rust 总字节 | 逐组大小差 | 逐组 PSNR 差 |
|---|---|---:|---:|---:|---:|---:|
| 合成图 | HEIC | 21 | 155,423 | 155,423 | 0 | 有损 0 dB，无损精确 |
| 合成图 | AVIF | 21 | 94,319 | 94,319 | 0 | 有损 0 dB，无损精确 |
| 公开图 Q75 | HEIC | 8 | 1,120,548 | 1,120,548 | 0 | 0 dB |
| 公开图 Q75 | AVIF | 8 | 502,786 | 502,786 | 0 | 0 dB |
| 高位深控制组 | HEIC | 15 | 192,919 | 192,919 | 0 | 无损精确 |
| 高位深控制组 | AVIF | 15 | 135,984 | 135,984 | 0 | 无损精确 |

在 8 份公开输入上，逐图 RGB PSNR 的算术平均值在两种实现间一致，HEIC 为 50.69647 dB，AVIF 为 44.35979 dB。两种编码器的质量刻度不同，这项对照只比较同一编码器在两套库中的表现。

本轮 88 组的 `mdat` 和整文件 SHA-256 均逐组一致。PSNR 与大小只代表这些输入和参数。`mdat` 一致指压缩数据一致，文件哈希还受品牌、属性和索引布局影响。当前 C 入口未支持混合编码集合、压缩数据任意透传、已读文件编辑、任意插件或强制 SharpYUV 转换。写出会在内存中构造完整文件，不支持分块编码到流。既有编码性能和内存专项单独评估。

## P12.6 静图关系、元数据与属性写入

在新建的编码上下文中先编码主图，随后可交错添加附图、元数据和属性。以下调用使用 libheif 1.23.7 的头文件和实际参数顺序，完整例子见 [C 客户端](../benchmarks/c-api/author.c)、[共用函数](../benchmarks/c-api/author.h)和 [C++ 客户端](../benchmarks/c-api/author.cc)。

| 用途 | 写入方式与回读检查 |
| --- | --- |
| 缩略图 | `heif_context_encode_thumbnail` 按边界框等比缩小，已放得下时成功且不返回新图。也可用 `heif_image_scale_image` 缩放，另行编码后调用 `heif_context_assign_thumbnail(ctx, thumbnail, master)`。1.23.7 的 C 声明形参名与实际顺序相反，按实现与 C++ 包装传入缩略图在前，写出 `thmb` 指向主图。 |
| 辅助图和深度图 | 先编码附图。用 `heif_item_add_raw_property` 关联必要的 `auxC`，载荷含四字节版本和标志、类型 URN 和结尾零。用 `heif_context_add_item_reference` 从附图向主图写 `auxl`。深度图的 HEIC 类型用 `urn:mpeg:hevc:2015:auxid:2`，AVIF 用 `urn:mpeg:mpegB:cicp:systems:auxiliary:depth`。回读检查附图不再作为可见主图、深度分类和解码像素。 |
| 元数据 | `heif_context_add_exif_metadata` 检查 TIFF 签名并写入相对偏移。XMP、通用四字符类型、MIME 和 URI 可直接附加，或先建 item 再用 `cdsc` 关联。可添加单条和多目标引用。 |
| 属性 | 支持项目名、原始属性含 UUID、用户描述、扩展语言、TAI 时钟和时间戳。回读核对项目 ID、属性值、必要标志和引用方向。 |

[32 组写入对照](c-author.csv)中每种格式各有 14 组 C、2 组 C++。C++ 使用上游 `heif_cxx.h`，包装层没有提供的操作经底层 C 接口完成。两套库各写 32 份文件，再由两套库分别通过相同的 C、C++ 程序回读。[测试脚本](../benchmarks/c-api/author.py)同时检查读者对同一文件的观察和两位写者生成的文件差异。混合用例含 16 个项目、9 个元数据块和 13 条引用，覆盖隐式 Alpha 项与显式添加的项目交错编号。

- 32 组 `mdat` 一致，30 组整文件逐字节一致。两组 `uri` 中，原版 `heif_context_add_generic_uri_metadata` 没有把 `item_uri_type` 写入 `infe`。Rust 保留 `urn:example:libheif:fixture`，文件各多 27 字节。两端对同一文件的结果一致。需要两种写者完全一致时，可用 `heif_context_add_uri_item` 和 `cdsc` 的组合。
- 两组 `compressed` 按原样存放预压缩 Deflate 数据。此处两套构建均未启用相应解压支持，C++ 自动解压均返回 `4/3005`。只验证存储、原始载荷和相同错误，未验证成功解压。
- 本批限新建的同编码格式静图集合。暂不支持读取旧文件后原地修改、任意循环引用或在主图前写入独立项目。Rust 对跨上下文句柄和缺少 TIFF 签名的 Exif 等输入执行额外检查。下方 357 份公开样本用于读取回归，写入互读使用上述可控样例。

## P12.7 Grid、叠加图和增益图写入

[C 客户端](../benchmarks/c-api/derived.c)与 [C++ 客户端](../benchmarks/c-api/derived.cc)按原版头文件编译。1.23.7 的 `heif_cxx.h` 没有专门的 Grid、叠加或增益图写入方法。C++ 用其公开包装类创建图像、管理句柄、编码和回读，缺少包装的操作调用底层 C 接口。两个提供方运行相同的二进制文件。

| 场景 | 调用方式与范围 |
| --- | --- |
| 整张 Grid | `heif_context_encode_grid(ctx, tiles, columns, rows, encoder, options, out)` 按行优先接收图像数组。1.23.7 的头文件形参名写成行在前，原版实现先取列再取行。2×1 用例验证实际顺序。输入图块先分配 ID，最后创建画布。 |
| 逐块提交 | 用 `heif_context_add_grid_image` 先创建画布，再用 `heif_context_add_image_tile` 按零起始的 x、y 坐标提交。选项和色彩值在创建时复制，单块编码完成即可释放输入图像。压缩包保留到写出。`dimg` 始终按坐标排列。支持右下裁边、画布旋转和乱序添加。新上下文中的未完成网格可查询主图 ID 和句柄，但暂不出现在顶层图像列表。 |
| 叠加图 | `heif_context_add_overlay_image` 按输入 ID 顺序叠加，支持重复图层、带符号坐标和 RGBA16 背景。显式调用 `heif_context_set_primary_image` 选择画布，原版会把参与叠加的图像隐藏。 |
| 身份派生图 | 用 `heif_context_add_item` 建立无载荷 `iden`，再关联尺寸、位深和单目标 `dimg`。作为隐藏的叠加输入测试。兼容原版在文件末尾的 `mdat` 内写出的单条零长度记录。普通编码图像仍按原规则检查数据范围。 |
| ISO 21496-1 | [共用示例](../benchmarks/c-api/derived.h)先编码底图和增益图，写入版本零 `tmap`，添加 `ispe`、`pixi`、`colr`，用一次 `heif_context_add_item_references` 按底图、增益图的顺序写入两个 `dimg` 目标。验证单通道、三通道及任一输入为 Grid。 |
| Apple 增益图 | 给增益图关联 Apple 的 `auxC` 类型和指向主图的 `auxl`。检查独立解码，未生成厂商私有标定数据。 |

[写入对照](c-derived.csv)由[互读脚本](../benchmarks/c-api/derived.py)生成。每份输出均由原版和 Rust 分别通过两个 C 客户端、一个 C++ 客户端读取。比较项目类型、属性、引用方向和顺序、画布描述符、媒体载荷、图块及整图 RGB。增益图比较 `tmap` 和两张图的像素，HDR 合成仍由 Rust 原生接口提供。

HEIC 和 AVIF 各 28 组，分别由 24 个 C 用例和 4 个 C++ 用例写出。共 112 份文件、672 次读取。**54 组双向互读通过，Rust 写出的 56 份均可由两端解码。** 56 组的媒体载荷、画布描述符及引用目标和顺序相同。另对每种格式各测试一次失败后的重试，跨上下文、越界、未填满时写出、重复坐标和错误尺寸均被拒绝，再提交合法图块所得文件与正常流程逐字节一致。

| 分组 | 组数 | 结果 |
| --- | ---: | --- |
| `identical` | 38 | 整文件相同。含非方形 Grid、倒序逐块写入、带 Alpha 的图块及 Apple 增益图。 |
| `layout` | 6 | `grid-overlay` 的 `iloc` 用不同的基址和相对偏移表达同一位置。`iden` 和 `grid-iden` 复用已有的 `ispe`，Rust 各少 20 字节。解码像素和图像关系一致。 |
| `iso-signaling` | 10 | 原版通用接口将增益图也列作可见静图。Rust 隐藏增益图并声明 `tmap` 兼容品牌，AVIF 还写出 `altr` 备选组。两种写法的底图、增益图像素和 ISO 参数一致。 |
| `non-miaf` | 2 | 原版写出的直接嵌套 `iovl` 带 `miaf` 标记，违反 MIAF 限制。原版在解码时、Rust 在打开时拒绝，错误均为 `2/0`。Rust 保留嵌套关系并仅声明通用 `mif1`，双方解码一致。这两组不计入双向通过数。 |

当前限新建的 HEIC 或 AVIF 同编码集合。单个上下文一次只能构建一张未完成的网格，期间不能写出或交错修改其他项目。重复、越界、格式不一致的图块会被拒绝。网格每边至多 256 块、画布单边至多 65,535 像素，整个集合受 1,000 个项目等限制。叠加图每层最多放置五次，Grid 和 iden 图层限不透明输入。通用编辑、修改已有图块和任意派生图组合仍待补充。

## P12.8 区域操作、显示属性和容器品牌

本批新增 22 个符号。用原版头文件编译 [C 图像处理程序](../benchmarks/c-api/areas.c)、[文件头探针](../benchmarks/c-api/brands.c)和 [C](../benchmarks/c-api/display.c)、[C++](../benchmarks/c-api/display.cc) 写入程序，切换动态库运行同一可执行文件。C++ 使用 `heif_cxx.h` 的图像、上下文、编码器和 HDR 接口，未封装的操作通过原生句柄调用 C 函数。[C++ 矩阵](compatibility/cpp.csv)本批新增 9 个 `ImageHandle` 方法的局部验证。

| 对照范围 | 结果 | 核对内容 |
| --- | ---: | --- |
| [裁剪与提取](c-areas.csv) | 224 / 224 一致 | 14 种布局各 8 组裁剪和 8 组提取，140 组成功、84 组预期错误。比较尺寸、采样、逐通道可见字节摘要、预乘、色彩信令和错误码 |
| [主图原生平面](c-areas-public.csv) | 350 / 350 可比输入一致 | 原生解码后分别提取和裁剪相同窗口。每个方向大于 9 像素时取起点 1、长度 8，短边保留全长。另有 6 份双方拒读，1 份只有 Rust 可读，均不进入区域操作一致率 |
| [文件头边界](c-brands.csv) | 76 / 76 一致 | 截断前缀、32/64 位长度、未知品牌、旧枚举、FourCC、JPEG、MIME、品牌列表分配与释放 |
| [公开样本探测](c-brands-public.csv) | 357 / 357 一致 | 校验每个源文件的 SHA-256，使用最多 8 KiB 前缀对照品牌、识别结果和错误码。识别成功不保证完整解码 |
| [写入及双向互读](c-display.csv) | 22 / 22 一致 | HEIC、AVIF 各 11 组。两版各写 22 份，逐对比较文件全文及 `mdat`，由两版分别读回每份输出。比较句柄、属性顺序、解码后的像素和显示字段 |

`heif_image_crop` 原地替换像素，起点错开色度采样网格时，对 4:2:0 或 4:2:2 插值至 4:4:4。`heif_image_extract_area` 分配独立图像，保留原有采样，对越过右边和下边的区域补边。两者限标准平面及交错布局，受本地分配上限约束。失败时保留源图。

编码后可设置 `clli`、`mdcv`、`amve`、`ndwt` 和 `pasp`。覆盖原句柄、重新取得的句柄、多图、Grid、空值、零值和重复设置。相同值去重，不同值按顺序关联。原版会写出多个可选显示属性，解码与句柄查询使用首项。每项仍须满足长度要求，冲突的必需属性仍会报错。Rust 的 `ImageIndex::hdr_metadata` 专用查询保留严格的重复属性检查。

新建静图可在编码前后设置主品牌、追加兼容品牌及切换 `unif`。写出时去重、补充自动生成的品牌并重算偏移。此处测试覆盖静图的统一 ID 声明。简单 `mini` 的互读结果另见 P12.10。另用两种格式分别验证读取文件后修改显示属性和品牌再写回，双方均返回 `4/0`。这些用例不计入成功的写出配对。

## P12.9 动画与多轨

[序列客户端](../benchmarks/c-api/sequence.c)用原版头文件编译一次。相同的可执行文件在独立进程中切换动态库，核对轨道 ID、默认轨、类型、时钟、样本描述、正反引用、重复次数、TAI、GIMI、URI 原始样本及结束状态。逐帧摘要按 Y、Cb、Cr 顺序输入可见字节，跳过步长补齐区，宽字按本机字节序处理。

| 输入 | 验证结果 |
| --- | --- |
| [HEIC 和 AVIF 双向写读](c-sequences.csv) | 两种格式各由两库分别写出低延迟和全帧内序列。8 组循环、4 组忽略编辑列表、4 组限制输出帧数，合计 16 组。时长、引用、逐样本信息、像素及结束码一致。HEIC 的 4 份文件另用 FFmpeg 保留解码器原生像素格式（`-pix_fmt +`）对照，避免全范围数值被压缩到视频范围。每份 3 帧均一致 |
| [公开动画](c-sequences-public.csv) | `image-sequence.heics` 的 24 帧和 Chimera 的 95 帧，119 个可见 YUV 摘要和逐帧时长均一致。解码结束均返回错误码 13 |
| [旧版 libde265 复测](c-sequences-1.0.15.csv) | 主结果使用 1.1.3。换成 1.0.15 后，Rust 写出的低延迟 HEIC 在原版第二轮的索引 4、5 处与 Rust 不同。FFmpeg 读出的 3 个物理帧均与 Rust 一致。测试按实际加载的版本和差异位置单列 |

C 接口按原版规则报告重复次数。无编辑列表时为 1，无法按原版模式解释列表时报告 0 并播放一次媒体时间线。无限循环报告 `UINT32_MAX`，输出还受 `max_sequence_frames` 限制。`ignore_sequence_editlist` 可逐次切换，图像与原始样本共享同轨读取位置。时长以轨道刻度计。

当前覆盖 HEIC、AVIF 视觉轨和 URI 元数据写入。[P13.4](p134-review.zh-CN.md)补充先静图后轨道的统一 ID、稀疏引用及复杂编辑列表回退。[P13.5](p135-review.zh-CN.md)覆盖先建轨道再写静图、延后分配 Alpha、混合编码读取、低延迟编码及写出时自动排空。通用音轨写入和其他辅助轨仍需逐项对照。Rust 原生序列能力单独记入 P10。写入期间会暂存帧，不能据此推断长视频的峰值内存。

## P12.10 注释、分量和非压缩图像

[27 组扩展检查](c-extensions.csv)中，24 组由两库分别写出 HEIC 和 AVIF，再让同一个客户端读回每份输出。覆盖 UTF-8 文本与语言、点、矩形、椭圆、多边形、折线、内联和引用蒙版、坐标映射、相机内外参、GIMI、OMAF 和简单 SDR `mini`。实体组用两库的文件构造相同的 `altr` 盒并验证枚举。调试输出检查写入的文件描述符有数据。另有 3 组分别核对分量与传感器、插件回调及 C++ 包装。

[可选构建](c-optional.csv)开启原版默认基线未启用的非压缩图像和动态插件。8 份 `unci` 文件覆盖不压缩、Deflate、zlib、Brotli 四种设置，核对反序写入的图块、分量 ID、GIMI 和每份 3,072 个像素分量值。内存访问另覆盖 12 种整数、浮点与复数类型，以及 Bayer、偏振、坏点和非均匀校正。C 文件互读目前限无符号平面子集，复杂传感器元数据和所有打包方式尚未逐一验证。

## P12.11 动态插件

[插件客户端](../benchmarks/c-api/plugins.c)检查静态注册、版本、解码回调、文件与目录加载、描述符、质量设置及释放。`LIBHEIF_PLUGIN_PATH` 按 Unix 规则使用冒号分隔。对照未设置、空值、双目录和空路径项。Cargo 默认仅显式加载可信插件。[P13.3 安装版](p13-packaging.zh-CN.md)的 `release` 自动扫描，`release-noplugins` 禁用动态加载。Cargo 选择 `plugin-discovery` 也能自动扫描，启用前请确认所有目录可信。原版和 Rust 都使用同一组原版头文件编译的插件，测试客户端将独立的动态库引用保留到库完成清理，避免原版清理时回调已卸载的代码。

[原版 libaom 插件对照](c-plugins.csv)从 v1.23.7 的插件源码构建。客户端按描述符地址识别新加载的编码器，解码时指定 `aom`。`extra` 为启用插件的原版。两份 AVIF 各 984 字节，四种写读组合得到相同的可见 YUV SHA-256。两个容器文件的字节内容有差异。其他第三方插件、转换到非原生像素布局、动态序列编码及跨平台卸载顺序仍需验证。

[P13.4 外置 AOM](p134-plugins.csv)新增编码前布局协商、整型和布尔及字符串参数、Alpha 分流、原生平面与宽字 RGB(A) 输出。见[双向互读条件与剩余范围](p134-review.zh-CN.md)。

## P12.12 C++、Go 与 JavaScript

[原版 C++ 接口](compatibility/cpp.csv)按 147 条声明跟踪。[补充客户端](../benchmarks/c-api/wrappers.cc)覆盖内存读取、编码器参数、颜色配置和 HDR 属性。构造、析构、回调和异常也由先前的 C++ 客户端覆盖。

[绑定测试](compatibility/test-bindings.csv)共 9 项。上游 C 程序检查头文件能编译。Go 直接编译上游 `heif.go`，运行 4 项原版测试和 100 个并发解码任务。另测两种格式的编解码、图像关系与缩放。Node-API 桥接原版 `post.js`，运行上游 3 项断言，比较 HEIC 和 AVIF 的 RGBA 摘要。Node 端句柄受类型和释放状态检查。浏览器 WebAssembly、Embind 二进制及独立 npm 发行包尚未验收。

完成本页前面的原版构建和 `check.sh` 后，以下命令可复跑额外检查。Go 需启用 cgo，Node 需安装 Node-API 头文件，可用 `NODE_INCLUDE` 指定位置。`--public` 依赖下文列出的公开样本缓存。默认对照库不具备动态插件与非压缩编解码能力，脚本用独立的对照构建补测。

```bash
bash bindings/go/check.sh
bash bindings/node/check.sh
bash benchmarks/c-api/plugins.sh

src=target/libheif-bench/libheif-1.23.7
build=target/c-api/extra
cmake -S "$src" -B "$build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=ON \
  -DENABLE_PLUGIN_LOADING=ON -DWITH_UNCOMPRESSED_CODEC=ON -DWITH_EXAMPLES=OFF \
  -DBUILD_TESTING=OFF -DWITH_GDK_PIXBUF=OFF -DWITH_LIBSHARPYUV=OFF \
  -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=OFF -DWITH_DAV1D=ON -DWITH_DAV1D_PLUGIN=OFF \
  -DWITH_AOM_ENCODER=ON -DWITH_AOM_ENCODER_PLUGIN=OFF -DWITH_AOM_DECODER=OFF \
  -DWITH_X265=ON -DWITH_X265_PLUGIN=OFF
cmake --build "$build" --target heif --parallel 2
export LIBHEIF_EXTRA="$PWD/$build/libheif/libheif.so.1"
bash benchmarks/c-api/plugins.sh
python3 benchmarks/c-api/extended.py --work target/c-api \
    --original target/libheif-bench/install/lib/libheif.so.1 \
    --rust target/c-api/rust/libheif.so.1 --extra "$LIBHEIF_EXTRA" --public --check
```


## 复跑全部样本

先按 [HEIC 公开样本说明](heic-public.zh-CN.md)和 [AVIF 官方样本说明](../benchmarks/avif-gain/README.md)准备本地缓存。默认路径为 `target/heic-public/data` 和 `target/avif-iso/official`。也可用 `--heic` 和 `--avif` 指定路径。输入逐份校验清单摘要，仓库只保留结果。

```sh
cargo build --manifest-path benchmarks/alpha/Cargo.toml --locked \
    --bin gain-alpha --target-dir target/alpha-oracle
python3 benchmarks/c-api/processing.py --work target/c-api \
    --original target/libheif-bench/install/lib/libheif.so.1 \
    --rust target/c-api/rust/libheif.so.1 --public --check
python3 benchmarks/c-api/regions.py --work target/c-api \
    --original target/libheif-bench/install/lib/libheif.so.1 \
    --rust target/c-api/rust/libheif.so.1 --check
python3 benchmarks/c-api/catalog.py --rust target/c-api/rust/libheif.so.1 --jobs 2 --check
python3 benchmarks/c-api/gain_cases.py --rust target/c-api/rust/libheif.so.1 --check
bash benchmarks/c-api/client.sh --rust target/c-api/rust/libheif.so.1 \
    --gain-alpha target/alpha-oracle/debug/gain-alpha --check
bash benchmarks/c-api/client.sh --planes --rust target/c-api/rust/libheif.so.1 \
    --gain-alpha target/alpha-oracle/debug/gain-alpha --jobs 2 --check
bash benchmarks/c-api/options.sh --check
python3 benchmarks/c-api/stream.py --rust target/c-api/rust/libheif.so.1 --jobs 2 --check
bash benchmarks/grid/build.sh
python3 benchmarks/c-api/progress.py --rust target/c-api/rust/libheif.so.1 --check
bash benchmarks/c-api/client.sh --filters --rust target/c-api/rust/libheif.so.1 --check
python3 benchmarks/c-api/background.py --rust target/c-api/rust/libheif.so.1 \
    --gain-alpha target/alpha-oracle/debug/gain-alpha --check
```

`check.sh` 运行全部合成图编码对照。准备好同一批公开样本并运行读取对照后，可再运行公开图重编码。

```sh
python3 benchmarks/c-api/encode.py --work target/c-api --public --check \
    --rust target/c-api/rust/libheif.so.1
```

`--planes` 将逐请求的两侧布局与各平面摘要写入 `target/c-api/c-planes-details.csv`。全量验收核对每份输入的九种结果及综合摘要。可加 `--resume` 复用客户端、动态库、输入及请求全部匹配的本地记录。切换外部解码器版本应使用新的工作目录。

GitHub CI 另运行上述四组受控样本。使用原版示例跑 ABI、契约、两种内存输入、两图多输出和 92 组非 Grid 选项，并核对 reader、资源限制、警告和合成 Grid 回调。完整 357 份及 36 份合成图由上述命令复跑。Rust 原生接口的 [HEIC](heic-public.csv) 与 [AVIF](avif-official.csv) 回归沿用各自格式、位深与动画口径，和 C 客户端单独验收。后续见[开发路线图](roadmap.zh-CN.md)。
