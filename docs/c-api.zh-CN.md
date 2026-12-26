# P12.0–1　libheif C ABI 与只读解码

在 Linux x86-64 上，使用 **libheif 1.23.7 原版头文件**编译、链接一次 C 程序，通过进程级动态库搜索路径切换到 Rust 实现。`heif-capi` 已导出 **51 / 466** 个符号，支持 HEIC 和 AVIF 静图或独立封面的交错 RGB8、RGBA8 输出。现有程序若还依赖其余 415 个符号，不能直接替换。请把试验库放在独立目录，避免覆盖系统安装。

## 构建并运行

只构建 Rust 库需要 Rust 1.85 或更新版本、C/C++ 工具链、pkg-config、dav1d 和 libde265 开发包。库直接使用 Rust 的容器和像素实现以及这两个解码器，无需链接原版 libheif。以下命令假定使用默认 Cargo 目标目录。

```sh
cargo build --locked --release -p heif-capi
mkdir -p target/c-api/rust
install -m755 target/release/libheif.so target/c-api/rust/libheif.so.1
ln -sfn libheif.so.1 target/c-api/rust/libheif.so
```

双库对照还需要 Linux x86-64、GCC、binutils、CMake、OpenSSL 开发包、Python 3.10+、[固定的 libclang](../tools/compatibility/requirements.txt) 和 [原版构建依赖](../benchmarks/libheif/build.sh)。在仓库根目录运行以下命令。`check.sh` 会自行构建 Rust 库并设置文件名。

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
| [Rust 导出](c-abi-rust.csv) | 51 | 50 个函数和只读数据 `heif_error_success`。两个 C 程序合计直接引用这 51 项 |
| [Rust 共享结构](../crates/heif-capi/src/layout.rs) | 4 | `heif_error`、`heif_init_params`、`heif_decoding_options`、`heif_color_conversion_options` 的大小、对齐和 26 个字段的偏移、大小与对齐 |

[探针](../benchmarks/c-api/abi.py)用 libclang 读取已安装的头文件，生成 C 断言并用 GCC 编译。对每个符号强制产生动态引用，检查 SONAME、实际装载地址所属文件的设备号和 inode。表中的函数签名来自原版头文件，ELF 只提供名称和类型等信息。Rust 的实际调用约定与行为还需真实 C 调用核验。版本查询返回目标 ABI 版本 1.23.7，不能用版本号推断 466 个入口都已可用。

[公开接口矩阵](compatibility/api.csv)将 18 项标为已实现并验证，33 项标为部分实现。部分实现包含两种解码器的发现与初始化、图像输入、属性和受限的像素输出。默认插件目录、动态注册、写入、序列播放、reader/writer、进度与取消回调未接入。

## P12.1　所有权和行为

- [C 客户端](../benchmarks/c-api/client.c)先取得主图句柄并释放上下文，再解码并释放句柄，最后读取图像。应用需为每个对象调用对应的释放函数，跨库分配与释放不能混用。
- 文件输入读入本库所有的缓冲区。`heif_context_read_from_memory` 复制输入。`heif_context_read_from_memory_without_copy` 借用调用方内存，必须保持可读且不可修改，直到上下文和最后一个引用该输入的句柄都已释放。解码后的图像独立持有像素。
- 使用 `heif_colorspace_RGB` 和 `heif_chroma_interleaved_RGB` 或 `heif_chroma_interleaved_RGBA`。读取 `heif_channel_interleaved`，每行按返回的 stride 前进。只读指针随 `heif_image_release` 失效。比较可见行的 SHA-256，不比较行尾填充。
- [契约程序](../benchmarks/c-api/contract.c)验证嵌套初始化、两张可见图片的枚举、非主图解码、无 Alpha 输入扩展为 RGBA、缺失通道与 9 条错误路径。[对照记录](c-contract.csv)包含 144 组版本 0–11 的选项复制。覆盖每个声明字段，复制指针本身，保留目标版本。
- 选项结构的分配和复制独立于解码行为。默认选项和空指针可用。显式请求当前未实现的转换、严格模式、解码器 ID 或回调会返回不支持。`num_library_threads` 等字段可复制。正的 `num_codec_threads` 优先，否则使用上下文线程设置。Rust 将解码预算限制在 1–16，未逐项复现原版区分图块线程与后端线程的调度。
- `heif_context_get_image_handle` 只接受已支持的可见图像。输入错误可能在读取阶段提前报告。错误消息是静态 C 字符串，调用方无需释放。跨库对照以失败阶段、主码、子码为准。

## 样本与结果

[357 份 C 客户端对照](c-read.csv)使用同一份可执行文件，各样本独立进程运行，启动时检查实际库路径。核对 ID、显示尺寸、ispe 尺寸、位深、透明与预乘标记、输出尺寸及可见像素。HEIC 集合中的 `av1-image.avif` 使用统一入口自动选择 AV1。在旧 HEIC 专用回归中该对照文件只被原版接受。

| 集合 | 信息与像素一致 | 双方拒读 | 仅 Rust 成功 | 仅原版成功 |
|---|---:|---:|---:|---:|
| 106 份 HEIC 集合 | 103 | 3 | 0 | 0 |
| 251 份官方 AVIF | 247 | 3 | 1 | 0 |
| 合计 | 350 | 6 | 1 | 0 |

350 份共同成功的样本中有 144 份 10/12 位源、43 份带 Alpha。**输出均为 8 位**。两份 10 位 AVIF 另需按原版选择矩阵系数，分别是 BT.2020 的矩阵 10 与 Display P3 的矩阵 12。沿用已验证的宽字系数，仅在 AVIF 专用转换中启用。

| 差异 | 原版 | Rust |
|---|---|---|
| `broken-truncated.heic` | 解码时 2/100 | 读取时 2/100，提前检查数据范围 |
| `truncated_elementary_stream.avif` | 解码时 6/1000 | 解码时 4/0 |
| `quebec_3layer_op2.avif` | 解码时 6/1000 | 可解码，缺少原版输出供比较 |

其余四份双方拒读的输入，阶段和错误码一致。另用 [36 份合成透明图](c-read-alpha.csv)覆盖 HEIC/AVIF、SDR/PQ/HLG、8/10/12 位 Alpha 与预乘/非预乘。共同核对 18 份预乘与 18 份非预乘的标记和 RGBA8 像素。这些样本单独计数。

### 复跑全部样本

先按 [HEIC 公开样本说明](heic-public.zh-CN.md)和 [AVIF 官方样本说明](../benchmarks/avif-gain/README.md)准备本地缓存。默认路径为 `target/heic-public/data` 和 `target/avif-iso/official`。也可用 `--heic` 和 `--avif` 指定路径。输入逐份校验清单摘要，仓库只保留结果。

```sh
cargo build --manifest-path benchmarks/alpha/Cargo.toml --locked \
    --bin gain-alpha --target-dir target/alpha-oracle
bash benchmarks/c-api/client.sh --rust target/c-api/rust/libheif.so.1 \
    --gain-alpha target/alpha-oracle/debug/gain-alpha --check
```

GitHub CI 使用原版示例跑 ABI、契约和两种内存输入。完整 357 份及 36 份合成图由上述命令复跑。Rust 原生接口的 [HEIC](heic-public.csv) 与 [AVIF](avif-official.csv) 回归沿用各自格式、位深与动画口径，和 C 客户端单独验收。后续见[开发路线图](roadmap.zh-CN.md)。
