# HEIC 增益图整栈基准

原版链路使用 libheif 1.23.7 的网格、逐块编码、图像编码、通用项目和引用写入接口。`reference.cc` 独立生成版本 0 的 ISO 参数及备用颜色属性。Rust 编码调用 `heif_heic::encode_iso_gain_map`。两个解码端复用[既有 ISO 实现](../heic-iso/README.md)，分别链接 libde265 1.1.3 和 libde265-rs。原版的 HDR 合成公式由独立 C++ 参考程序执行。

## 运行

在仓库根目录准备与原版对照相同的安装目录。需要 Linux、Rust 1.85 及以上、C++17、Python 3.11 及以上、NumPy、pkg-config 和 x265 4.1 多位深动态库。原版同时开启 x265 和 libde265。两个编码程序应动态加载同一份 x265。使用可写工作目录，指定一个尚未创建的结果目录。

```bash
export UPSTREAM="$PWD/target/de265-compare/upstream"
export GAIN_WORK="$PWD/target/gain-encode"
export SDK=/path/to/libde265-rs/target/de265/lib
export PKG_CONFIG_PATH="$UPSTREAM/de265-install/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
export LD_LIBRARY_PATH="$UPSTREAM/checkout/target/libheif-bench/install/lib:$UPSTREAM/de265-install/lib:$(pkg-config --variable=libdir x265)"
export LIBRARY_PATH="$LD_LIBRARY_PATH"
export OMP_NUM_THREADS=1 MKL_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
bash benchmarks/heic-gain/build.sh
python3 benchmarks/heic-gain/run.py --sdk "$SDK" --output "$GAIN_WORK/results"
```

默认运行 512×384 合成图。加 `--phone /path/to/P17.heic --three /path/to/T01.heic` 启用两份本地输入。P17 要求定向后 3024×4032 单通道半尺寸增益图，Display P3。T01 要求 3840×2160 三通道半尺寸增益图，sRGB。两端先逐字节比较输入的主图与增益采样。两份图分别做中心裁切并复用对应增益纹理，P17 底图再转换至 sRGB。对照组统一采用正向 0 至 2 档、单位伽马、两端偏移 1/64。特意固定参数以隔离编码差异，裁切样本的画质相对编码前的统一输入计算。另见[保留源参数的全分辨率核验](full/README.md)。

## 独立解码验收与图块并发

本轮只对解码合成验收速度和内存。用下列命令代替上方运行命令，使用新的结果目录。两份裁切样本可按前述方法传入。

~~~bash
python3 benchmarks/heic-gain/run.py --sdk "$SDK" --work "$GAIN_WORK" \
    --output "$GAIN_WORK/decode-check" --decode-only --check-tiles --link-control
~~~

- `--decode-only` 保留两端 Q80、Q90 编码、文件大小、PSNR 和互操作检查，正式计时仅包含 Q90 默认文件的解码与 HDR 合成。原有不带开关的命令保留编码计时，供独立专项使用。
- `--check-tiles` 用总线程数作为并发图块数。每块使用单个编码器线程，逐块比对单线程默认编码的载荷和参数集。增益图使用全部预算，对照同预算的默认结果。另测每份输出与原始输入的 PSNR，交叉校验双端读取。结果保存在 `tiles.csv`，排除在性能统计之外。
- `--link-control` 在每组正式计时后另测带编码特性的 Rust 构建。它复用相同解码代码、同一份 HEIC 和同一个 libde265-rs，先逐字节核对线性 RGB16。结果保存在 `control.csv`。它与独立构建的差值反映两个进程的峰值变化，不能视为某个库的独占内存。
- `build.sh` 使用 heic-iso 的独立清单编译解码程序，加载依赖由 `ldd` 核对。解码程序加载无关的 x265 时拒绝验收。原版依旧使用带 x265 的 libheif 构建。具体依赖及工作程序摘要记录在 `host.json`。

参见[本轮结果与追加复测](../../docs/heic-gain-fast.zh-CN.md)。

## 计量与正确性

- x86-64 使用逻辑 CPU 4 或 0、1、3、4，双核 ARM64 使用 1 或 0、1。进程继承固定的 CPU 亲和性。两端逐块压缩 2×2 等大主图，再压缩一张增益图。x265 使用 medium、ssim，一个帧线程，其余预算用于工作池。单线程关闭池。主图及彩色增益图为 4:2:0，单通道为 4:0:0。
- Q80、Q90 都做交叉读取和质量核对。正式计时固定 Q90。每端预热两次，交替顺序做 12 轮，每次独立子进程。耗时取中位数，峰值 RSS 取每端的最大值，包含输入和输出。文件读取、写盘、像素检查、从原图裁切和估计增益图不计时。加 `--verify-only` 跳过计时。
- 编码从内存中 RGB8 与预计算纹理到完整的内存 HEIC。解码双方读取同一份 Rust 文件，输出 1 档余量的线性 BT.2020 RGB16。两端写出的文件均须经双方解析和解码。独立检查 `iloc`、`dimg` 顺序、隐藏位、颜色属性、参数集和压缩载荷。NumPy 以解码得到的采样重新插值并计算输出，最多容许 1 个 RGB16 码值的舍入误差。
- 正式成绩以 `trials.csv` 为准。每轮保留纳秒、峰值 KiB 和字节数。`summary.csv` 按项目判定耗时至少加速 2 倍且峰值至少下降 30%。`quality.csv` 中 PSNR 满量程为 255 或 65535。差值全为零时 PSNR 留空。只保存匿名指标和构建信息。
- 需要独立分析 x265 耗时可使用下面的重放工具。它对每个工况先比对完整文件，再计入 3 次带计时器的重放。记录 4 个主图块、增益图的原生调用和最终封装耗时。此诊断不参与验收。

```bash
cargo build --release --locked --offline --manifest-path benchmarks/heic-gain/profile/Cargo.toml --target-dir "$GAIN_WORK/profile"
python3 benchmarks/heic-gain/profile/cost.py --work "$GAIN_WORK" --sdk "$SDK" \
    --phone /path/to/P17.heic --three /path/to/T01.heic --output "$GAIN_WORK/profile.csv"
```

## 10 位反向互操作

另需 FFprobe。按前文设置环境，使用 x265 4.1 的 10 位接口。独立的合成对照覆盖 PQ、HLG，单组与三组参数，在底图或备用原色中应用增益。逐项核对元数据、增益图、RGB10 底图、备用端点、1 档线性 RGB16 及 PQ、HLG RGB10 输出。以 192×128 的底图和 96×64 的增益图核验互操作。它们不计入手机原生实拍或性能验收。

```bash
cargo build --release --locked --offline --manifest-path benchmarks/heic-gain/reverse/Cargo.toml --target-dir "$GAIN_WORK/reverse-build"
python3 benchmarks/heic-gain/reverse/check.py --make "$GAIN_WORK/reverse-build/release/make-reverse" \
    --bin "$GAIN_WORK/bin" --sdk "$SDK" --output "$GAIN_WORK/reverse.csv"
```

[配对图像重新生成增益图](derived/README.md)另测从原图还原 SDR 与线性 HDR、推导半尺寸纹理、Q90 底图与无损增益图写入、双端回读。原始增益参数和推导参数分别计量重建误差，避免把变化归结于封装。

## RGB 转换与融合乘加诊断

Linux x86-64 上须有 FMA、GNU objdump、可用逻辑 CPU 0、1、3、4 和此前由本机 CMake Unix Makefiles 生成的可信 libheif 构建目录。脚本复用其编译和链接命令，以 `-mfma` 重新编译原版 `rgb2yuv.cc`，分别使用 `-ffp-contract=fast` 与 `off`，将临时库链接到独立目录。其余对象、x265 和 Rust 程序均保持不变。若需要运行多次，请更换工作目录。仅核对画质和文件大小，使用单核和双核预算，不计时。

~~~bash
bash benchmarks/heic-gain/replay.sh --phone /path/to/P17.heic --three /path/to/T01.heic
~~~

输出位于 `$GAIN_WORK/replay-fast` 与 `$GAIN_WORK/replay-off`。省略图像参数可只测合成图。比较每一行的质量参数、文件字节数、载荷和解码结果。跨平台核对时需使用对应的线程预算及相同输入。
