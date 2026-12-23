# HEIC ISO 21496-1 解码与 HDR 合成基准

详见[单通道实拍](../../docs/heic-iso.zh-CN.md)、[三通道与 OPPO 实拍](../../docs/heic-iso-rgb.zh-CN.md)和[华为与三组参数对照](../../docs/heic-huawei.zh-CN.md)。只在本地测试有权使用的原始文件，默认不联网、不上传照片。此前的正式验收使用 Linux x86-64。下方另有原生 Linux ARM64 和 x86-64 的复测流程。

## 本地筛选

仅查看 HEIF 元数据可以直接在项目根目录运行以下命令。无需编解码器，输出按输入顺序从 1 编号，列出关联项、应用方向后的增益图尺寸、参数组数、颜色空间标志及两端亮度余量。对受支持的 OPPO 文件另列本地增益图和源 JPEG 的 APP2 状态。识别到限定的 Mate 70 Pro 异常布局会报告 `Huawei uncalibrated`，提取前仍需解码并检查色度。遇到可诊断的损坏参数会列出零分母与关联扩展的长度，仍以失败状态退出。没有本地增益图或主图关联 `tmap` 时显示 `no primary tmap`。文件无效或不支持时继续检查下一个文件并返回非零退出码。此步骤不验证像素是否可解码。

```bash
cargo run -q -p heif-core --example inspect-iso -- /path/to/photos/*.heic
```

针对 10 位反向原图，运行 `cargo run -q -p heif-core --example inspect-iso -- --reverse10 /path/to/photos/*.heic`。按输入序号输出主图位深、NCLX 传递函数、ISO 增益方向和候选标记。它检查主图所引用的每个 HEVC 图块与可用的 pixi，要求 10 位、传递函数 16 或 18、主图亮度余量大于备用图。未标注 NCLX 的输入需另行检查。候选标记无法证明拍摄设备、直出来源或码流正确性。

检查输出中 `base_size` 是应用方向后的网格主图尺寸，`base_nclx` 和 `tmap_nclx` 分别列出底图与备用图的原色、传递函数及矩阵编号，`tmap_icc_bytes` 为备用图的 ICC 配置长度。缺失的颜色信号不打印。加 `--properties` 可分别列出主图、关联 `tmap`、增益图的静态属性。输出 `clli` 为 MaxCLL/MaxFALL，`mdcv_min_max` 为解码后的最小/最大母版亮度，单位均为 cd/m²。缺失值显示为 `-`。即使参数校验失败，仍可检查已识别项目的静态属性，失败状态保持不变。

```bash
cargo run -q -p heif-core --example inspect-iso -- --properties /path/to/photos/*.heic
```

## 可比范围

- A 使用 libheif 1.23.7 与 libde265 1.1.3 从公开 API 读取 HEIF 项、引用、原始 `tmap` 和两张图的像素。原版没有专用 ISO 合成接口，[C++ 程序](reference.cc)负责解释参数、放大增益图、应用增益及输出线性 RGB16。
- D 使用 libheif-rs 的 `decode_iso_hdr_with_threads` 和 libde265-rs。主图以条带为单位直接合成到输出缓冲区。
- 两端输入均要求无 Alpha 的 HEVC Grid 主图，支持 8 位 sRGB 和反向映射的 8 或 10 位 PQ、10 位 BT.2020 HLG 底图，默认以主图原色合成到完整备用亮度余量。标准路径读取 HEIF `tmap` v0。单组参数用 Y8，可处理特定三星 4:2:0 辅助网格的 Y 平面。三组参数用 RGB8，每个通道各有一组参数。应用各自方向后，支持等大、半宽半高或四分之一宽高。三组参数另允许两轴严格同比的 1 至 4 倍放大。单组参数且 gamma 等于 1 时还接受四分之一高度向上对齐至偶数。
- Mate 80 Pro 与 Pura 70 Pro+ 有效单组参数走标准路径。限定的 Pura 布局另允许接近同宽高比的 2–4 倍非整数缩放，记录 `scale=0`，用两组实际宽高分别计算像素中心。三组参数只按 HEIF `tmap` 判定，JPEG APP2 和带色度平面的标量图不属于该组。
- OPPO 单独运行。A 使用 C++ 解析本地 `jxrs` 参数和 JPEG 位置，D 使用 `decode_oppo_hdr_with_threads`。两端以相同的 libturbojpeg 解码已对齐的半宽半高 JPEG。只比较这一参数解释下的结果，不验证厂商屏幕渲染。
- 每个模式先独立比对主图、派生项、增益图 ID 和全部参数，再逐字节比对增益图 Y8 或 RGB8、主图 RGB8 或 RGB10、合成 RGB16。OPPO 私有记录没有 HEIF 派生项和增益图 ID，这两列填 0，元数据状态列为 `jxrs_equal`。中间像素只写入临时文件。正式计时重新读取元数据并解码完整图像。

## 计分边界

每端每图先预热两轮，再按 AD、DA 交替执行 12 轮，每轮每端各启动一个新进程。内存 HEIC 到线性 RGB16 的耗时包含读容器、方向处理、两张图解码、插值、增益恢复与最终写入。进程启动、全局初始化、磁盘读取和结果导出放在计时外。进程峰值使用 Linux `wait4` 的 `ru_maxrss`，包含运行库、输入、解码器、临时内存和全部 RGB16 输出。取每端 12 次最大值，保留全部有效轮次。

单核关闭原版图块并行。双核显式设置原版两路图块并发和两个 C++ 合成线程。四核使用原版默认最多四个图块并发，随后 C++ 用四线程合成。Rust 按相同线程预算依次处理增益图与主图，每个码流只请求一个解码线程。请记录 Linux 透明大页配置，本次为 `madvise`。

## 构建

与 Apple HDR 基准共用上游构建工具和运行库。需要 Git、curl、CMake、GNU make、GCC/G++、pkg-config、binutils、Rust 1.85+、Python 3.11+、NumPy、x265、dav1d、libaom 开发包与 FFmpeg。从项目根目录开始，将实际工具和构建产物放在 Git 忽略的 target 目录。下面使用新的构建目录，已有相同依赖可复用。

```bash
set -eu
git clone https://github.com/lgdu/libde265-rs.git ../libde265-rs
git -C ../libde265-rs checkout --detach 89767a9ef380b480f34fd1abb15bbbe7db4f7ecd
unset CARGO_TARGET_DIR
(cd ../libde265-rs && sh tools/build-c-api.sh)
mkdir -p target/iso-local target/de265-compare
cp -R benchmarks/heic-hdr/upstream target/de265-compare/
cp -R benchmarks/heic-iso/src benchmarks/heic-iso/*.cc benchmarks/heic-iso/*.sh benchmarks/heic-iso/*.py target/iso-local/
(
  cd target/de265-compare/upstream
  git clone https://github.com/lgdu/libheif-rs.git checkout
  git -C checkout checkout --detach 6f3b2159a4eb0cfe2423c20897a951d99bd9f57c
  bash build-release.sh
  bash build-heif.sh
  export LD_LIBRARY_PATH="$PWD/de265-install/lib"
  python3 check-release.py
)
cd target/iso-local
bash build.sh
```

若要复测 OPPO，在上面的 `target/iso-local` 中用下面的命令替换最后的 `bash build.sh`。正式测试两端均链接 libturbojpeg 2.1.5，运行脚本会检查动态库位置及两端库文件的散列。这个版本固定仅用于复现实验，库的 `oppo` 特性需要 libturbojpeg 2.0 或以上。启用 OPPO 后，同一个程序仍可运行 ISO 基准。各终端均需设置 `TURBO_DIR`。

```bash
export TURBO_DIR="$(pkg-config --variable=libdir libturbojpeg)"
OPPO=1 bash build.sh
```

## 复测

保持照片顺序和 CPU 亲和性一致。选择在本机可用的四个逻辑 CPU，下面的 4、0,1,3,4 是本次测量使用的编号。每次指定新输出目录。若 Python 临时目录位于受限文件系统，可用 TMPDIR 选择足够的本地临时空间。逐字节对照使用未命名临时文件，仅在校验时保存像素。结果以 I01、I02 等编号记录，无需上传图片。

```bash
taskset -pc $$
photos=(/path/to/photos/*.heic)
python3 run.py --cpu 4 --output single --photos "${photos[@]}"
python3 run.py --parallel --cpu 0,1,3,4 --output parallel --photos "${photos[@]}"
python3 audit.py single parallel
```

OPPO 目录单独计分。请分别为标准三通道、标准单组参数和厂商路径指定独立结果目录。不同批次中的 I01 均表示该批输入的第一张。

```bash
oppo=(/path/to/oppo/*.heic)
python3 run.py --oppo --cpu 4 --output oppo/single --photos "${oppo[@]}"
python3 run.py --oppo --parallel --cpu 0,1,3,4 --output oppo/parallel --photos "${oppo[@]}"
python3 audit.py oppo/single oppo/parallel
```

### Mate 70 Pro 外部曲线实验

仅用于已确认的异常布局。严格 ISO 不接受 5 个零分母。实验两端均显式使用 Pura 70 Pro+ 样本中观察到的最小增益 0、最大增益 2、gamma 1 和零偏移。原图的目标亮度余量有效，直接读取。A 在计时内仅对输入内存中独立 fragment 辅助项的 `rloc` 清除 essential 标志，解决上游拒绝加载的问题。D 使用 `decode_huawei_hdr_with_threads`。记录 `external_equal`，结果不并入有效 ISO，也不能证明原厂标定。

```bash
damaged=(/path/to/uncalibrated/*.heic)
python3 run.py --huawei-external --cpu 4 --output external/single --photos "${damaged[@]}"
python3 run.py --huawei-external --parallel --cpu 0,1,3,4 --output external/parallel --photos "${damaged[@]}"
python3 audit.py external/single external/parallel
```

### 计分

若有不匹配，脚本跳过该图的计时，对其余图完成测试后返回非零退出码。pixels.csv 记录验证状态，trials.csv 存储每轮时间 ns 与峰值 KiB。summary.csv 记录各图耗时中位数 ms、峰值最大值 MiB、加速比和内存降幅。达到 2× 加速和 30% 降幅须同一张图两项同时通过。失败日志有可能包含错误环境信息，请在本地复核再分享。

## 独立数值校验

按正式结果中的相同照片顺序运行。第一条命令使用独立的双精度公式和归一化像素中心抽检 Rust 实现，覆盖四边和图块交界。超过 1 个 16 位码值即失败。第二条命令计算至少一个通道超过参考白的像素数。相对参考白的最大通道值不能换算为屏幕亮度。第三条逐字节检查 Rust 单线程和四线程 RGB16。

```bash
python3 check-reference.py --pixels single/pixels.csv "${photos[@]}" > numeric.csv
python3 highlights.py --pixels single/pixels.csv "${photos[@]}" > highlights.csv
python3 threads.py --pixels single/pixels.csv "${photos[@]}" > threads.csv
```

OPPO 复核时把三行中的 `single/pixels.csv` 改为 `oppo/single/pixels.csv`，并换成对应的 `"${oppo[@]}"`。脚本根据 CSV 中的 `mode` 选择协议。

可用 `--verify-only` 单独核对输出，跳过性能计分。用 `--sdk` 指定另一份 libde265-rs 动态库的目录。请勿公开照片、EXIF、私有文件名或未检查的运行日志。

## 指定亮度余量和输出原色

[显示输出对照](../../docs/heic-display.zh-CN.md)使用 `--display-bt2020`，只适用于标准 ISO 模式。在上述本地构建目录，使用同一批文件、相同顺序分别运行两次。按实际可用核心替换 CPU 列表。

```bash
python3 run.py --display-bt2020 --cpu 4 --output display/single --photos "${photos[@]}"
python3 run.py --display-bt2020 --parallel --cpu 0,1,3,4 --output display/parallel --photos "${photos[@]}"
python3 audit.py display/single display/parallel
python3 check-reference.py --pixels display/single/pixels.csv "${photos[@]}" > display/numeric.csv
python3 threads.py --pixels display/single/pixels.csv "${photos[@]}" > display/threads.csv
python3 highlights.py --pixels display/single/pixels.csv "${photos[@]}" > display/highlights.csv
```

两端都将 1 档限制在底图和备用亮度余量之间，在线性空间转换至 BT.2020，再裁剪、量化为 RGB16。D 通过 `decode_iso_hdr_with_options` 请求该输出。增益图的 `headroom` 列保留文件中备用图的亮度倍数，`output_stops` 记录实际输出档位，`source_primaries` 和 `output_primaries` 分别标识输入与输出原色。默认模式保留原有计分方式。勿将两种输出混合统计。

## 原生 ARM64 和 x86-64 分组复测

[上轮报告](../../docs/heic-neon.zh-CN.md)分开记录双核和四核。一次运行内 A、D 两端绑定相同的 CPU 集合。直接使用 `threads.py` 检查双核结果时请加 `--workers 2`。

请在实际计时的 Linux 主机上从头执行“构建”步骤，包括 libde265-rs、上游依赖及两端工作程序。使用相同的 1.23.7、1.1.3 和 `89767a9e` 版本。保留 `build-ref.sh` 的 `-ffp-contract=off`，以免融合乘加改变最终量化结果。QEMU 只用于功能验证。ARM64 耗时和峰值 RSS 需要在原生 ARM64 硬件上独立验收。

在 `target/iso-local` 运行下列命令。按本机亲和性替换 CPU 编号，大小核机器请选同类核心。ARM64 使用 `aarch64`，AVX2 主机改用 `x86_64`。T01、S01 依次为 OpenHarmony 测试图和 Sony 相机导出图。将本地 10 张华为、9 张 iPhone 文件按上轮编号排序，两个扩展名通配符仅作示例。

```bash
arch=aarch64
opts=(--arch "$arch" --single-cpu 1 --parallel-cpus 0,1)
# 四核机器可改用 --single-cpu 4 --parallel-cpus 0,1,3,4，实际编号取决于可用 CPU。
python3 native.py "${opts[@]}" --channels 3 --output "$arch/rgb" \
    --photos /path/to/T01.heic /path/to/S01.heic
python3 native.py "${opts[@]}" --channels 1 --output "$arch/huawei" \
    --photos /path/to/huawei/H*.heic
python3 native.py "${opts[@]}" --channels 1 --output "$arch/iphone" \
    --photos /path/to/iphone/P*.heic
```

[native.py](native.py) 检查工作程序的 ELF 架构和所选 CPU 的 `asimd` 或 `avx2` 标志。每批只接收一种参数组数，常规组要求 sRGB 或 Display P3 转换到 1 档线性 BT.2020。新增的派生对照组允许 PQ BT.2020 底图。每个输出目录须为新目录。脚本调用 `run.py --display-bt2020` 执行单核和并行（双核或四核）各 2 次预热、12 轮交替计时，再由 `audit.py` 复算。每台机器上新增的四个派生用例共 192 次正式测量，原两张三通道对照共 96 次正式测量，19 张单组参数手机图共 912 次。使用自定义依赖目录时可传 `--sdk` 和 `--upstream`。

两种线程预算的原始记录分别写入 `single/`、`parallel/`。脚本比较输入、运行库、程序和像素核对记录，另生成 `threads.csv`、`check-reference.csv` 和 `highlights.csv`。全部复核完成后才写入 `host.json`，其中记录架构、CPU 编号、页大小和透明大页设置。复核通过表示测量有效，每张图是否同时达到两项目标请查看对应 `summary.csv` 的 `D_both`。

## 单独复核静态属性

从仓库根目录运行以下命令。可省略 `--photos` 只测合成数据，或用 `--prefix` 指向 libheif 1.23.7 安装目录。该对照独立于像素计时，只比对主图静态属性。按 ID 读取其他图像项的行为由 heif-core 测试覆盖。

```bash
python3 benchmarks/heic-iso/metadata/check.py --photos "${photos[@]}"
```

## 分开检查显示选项的耗时

从仓库根目录可用下面的示例对同一批图单独诊断。依赖和链接路径与 D 端一致，先确认动态链接使用目标 libde265-rs。示例固定单线程，对每张文件在内存中依次预热三种输出，再遍历六种顺序。每次都重新解码和合成，每种输出有六次计时。输出只记录输入编号和数值。诊断在同一进程内复用分配器，不计入 A/D 成绩或峰值 RSS。

```bash
cargo build --release -p heif-heic --example iso-display-timing --locked --offline
LD_LIBRARY_PATH=../libde265-rs/target/de265/lib taskset -c 3 \
    target/release/examples/iso-display-timing "${photos[@]}" > timings.csv
```

`native` 使用完整备用亮度余量，`one` 只将余量限制到 1 档，`bt2020` 在同一亮度限制下指定 BT.2020 输出。相邻模式的耗时差涵盖选项改变后触发的整条路径，不能直接当作矩阵乘法单个函数的耗时。

## BT.2020 条带微基准

[19 张手机图复测](../../docs/heic-bt2020.zh-CN.md)沿用上面的 `--display-bt2020` 命令。另用以下命令在支持 AVX2 的 x86_64 主机上拆分分析内核耗时。请先配置本机的 libde265 链接与加载路径，再按本机可用核心更换 CPU 编号。

```bash
taskset -c 2 cargo test --release --locked -p heif-heic --features bench \
  --lib matrix_stages -- --ignored --nocapture
```

每条 `stage` 记录含阶段、轮次、像素数和纳秒数。每项预热 64 行，测量 7 轮，每轮 2,048 行，每行 512 像素。以每像素纳秒数的中位数比较同一输入上的标量与 AVX2 实现。矩阵输入已经线性化，另测的完整行路径包含查表和插值。各阶段独立计时，有重叠，不能相加作为总耗时。内核测试没有容器、解码器和完整输出分配，正式验收仍按整进程口径。


## 三通道非整数缩放与反向映射

[分组成绩](../../docs/heic-iso-advanced.zh-CN.md)将四个合成对照、原两张三通道对照和 19 张手机实拍独立统计。合成对照都来自同一份 903124 字节的 OpenHarmony 测试资源 T01。请先在本地准备有权使用的输入，脚本会检查文件结构和待改字段。生成目录须为新目录。以下命令在构建目录运行，沿用上面的 `opts` 数组。

```bash
python3 variants.py /path/to/T01.heic cases
photos=(cases/{F01,R01,G01,X01}.heic)
python3 native.py "${opts[@]}" --controls --channels 3 --output "$arch/variants" \
    --photos "${photos[@]}"
python3 run.py --verify-only --output exact-native --photos "${photos[@]}" cases/Y01.heic
python3 check-reference.py --pixels exact-native/pixels.csv "${photos[@]}" cases/Y01.heic
```

`--controls` 依次核对 F01 的 24/11 放大、R01 的 PQ 反向映射、G01 的 Display P3 工作原色、X01 的三项组合。Y01 只做额外校验，含不同的 gamma 和非对称偏移。生成器保留 HEVC 图像切片。改变 PQ 信号只改变码值解释，不能据此判断相机的 HDR 还原效果。

`base_transfer` 记录 sRGB 的 13、PQ 的 16 或 HLG 的 18。仅在 `use_base_colour_space=0` 时读取备用原色。Rust 从 `tmap` 自身的 NCLX 或受支持的 ICC 获取原色。上游缺少等价的 `tmap` 颜色读取接口，C++ 对照在计时内单独遍历 `ipma` 和 `ipco`，只验证明确的 NCLX。使用底图原色时，`alternate_primaries=2` 表示未使用备用原色。两端在采样点间先对增益编码值做双线性插值，再应用每通道曲线。校验脚本按 D65 色度坐标独立构造矩阵，以双精度直接计算 PQ、带符号的增益以及两次色域转换。

### 额外的 PQ 数值校验

[Seine 转码工具](fixtures/seine.py)可离线处理 [libavif 测试数据](https://github.com/AOMediaCodec/libavif/tree/main/tests/data)中的两份 Seine HDR 向量。它要求 FFmpeg、ffprobe 能列出并解码 AVIF 的两个视频流，且 FFmpeg 启用 libx265。脚本保留 PQ 信号、备用 sRGB 原色与文件末尾的原始三通道参数，将全范围 10 位 YUV 4:4:4 码值按比例舍入到 8 位后再无损编码为 HEVC。两份输入共享同一场景，增益图分别为半尺寸与等大。只用于验证解码和合成数学，不参与 HEIC 原生样本验收。请将下方路径替换为本地目录，在 `target/iso-local` 下执行。

```bash
recipe=../../benchmarks/heic-iso/fixtures/seine.py
data=/path/to/libavif/tests/data
python3 "$recipe" "$data/seine_hdr_gainmap_small_srgb.avif" small.heic
python3 "$recipe" "$data/seine_hdr_gainmap_srgb.avif" full.heic
python3 run.py --verify-only --output seine --photos small.heic full.heic
python3 check-reference.py --pixels seine/pixels.csv small.heic full.heic
python3 threads.py --pixels seine/pixels.csv small.heic full.heic
```

要复查 1 档 BT.2020 输出，给 `run.py` 增加 `--display-bt2020`，同时更换输出目录及两个校验脚本读取的 CSV 路径。

## 10 位 PQ 和 HLG 底图

[反向合成与手机实拍结果](../../docs/heic-iso10.zh-CN.md)使用 10 位 HEVC Main 10 底图和 RGB8 增益图。两端先验证解码后的完整 RGB10 码值，每个分量存入 16 位小端字的低 10 位。PQ 按 ST 2084 还原亮度。HLG 按 BT.2100 在 BT.2020 场景线性域计算亮度相关的 OOTF，采用 1000 cd/m² 显示峰值和 1.2 系统伽马，二者均以 203 cd/m² 为参考白。计分的最终输出保持 1 档、线性 BT.2020 RGB16。

准备可处理 10 位输入和输出的 x265 4.1 CLI、NumPy 和本地 T01 文件。两平台都用关闭汇编的 x265 构建，启用 HIGH_BIT_DEPTH，禁用浮点收缩。下例在构建目录运行，使用前文的 `opts` 和默认基线库路径。输入和生成文件均留在本地。

```bash
up=../de265-compare/upstream
recipe=../../benchmarks/heic-iso/fixtures/hdr10.py
LD_LIBRARY_PATH="$up/de265-install/lib:$up/checkout/target/libheif-bench/install/lib:${TURBO_DIR:-}" \
  python3 "$recipe" --worker bin/reference --x265 /path/to/x265 /path/to/T01.heic cases10
photos=(cases10/{Q01,L01,Q02,L02}.heic)
python3 native.py "${opts[@]}" --hdr10 --channels 3 --output "$arch/hdr10" --photos "${photos[@]}"
python3 run.py --verify-only --output exact10 --photos "${photos[@]}"
python3 check-reference.py --pixels exact10/pixels.csv "${photos[@]}"
```

`--hdr10` 强制按 Q01、L01、Q02、L02 顺序检查位深、传递函数、原色、增益图尺寸和亮度余量。Q 表示 PQ，L 表示 HLG，01 在 BT.2020 应用增益，02 在 Display P3 应用增益。各自的底图和备用图余量为 2 档和 0 档，默认输出权重 −1，1 档输出权重 −0.5。生成器将 T01 的 sRGB 主图线性化，转换到 BT.2020，生成 PQ 或 HLG 信号，再按有限范围编码 YUV 4:2:0。复用原增益图供数值与性能测试，不能据此评估相机的色调还原效果。

另外可给上节的 `seine.py` 增加 `--keep-10-bit`，保留两份 PQ 4:4:4 样本的 10 位码值。手机原图用 `native.py --channels 1` 单独跑，不传 `--hdr10`。仅凭 HEVC Main 10 标志无法判断是否具备反向增益图，还需核对底图传递函数、`tmap` 引用顺序和两端亮度余量。

### 单独验证 10 位手机原图

`check-wide.py` 无需增益图。它检查输入是否为 10 位 Grid，对比上游单核、Rust 单核和四线程的完整 RGB10，临时输出在比较后关闭，CSV 仅记录顺序编号、几何信息和差值。该命令不计时。

```bash
python3 check-wide.py --output wide.csv --photos /path/to/10bit-grids/*.heic
```

### 跨架构舍入

正式门槛要求与**同平台**基线的底图、增益图和最终 RGB16 逐字节一致。小端 ARM64 上，原版 GCC 构建对 10 位 4:2:0 有限范围矩阵 9 的绿色通道执行融合乘加，Rust 的 RGB10 LE 实现保持相同顺序。输入 Y、Cb、Cr 为 248、462、489 时，绿色分量在 ARM64 取 240，x86-64 取 239。两个 HLG 样本的跨架构核对均在同一个像素遇到此差异。独立数学抽查和跨架构对照分别记录，不放宽同平台一致性要求。

### ICC 曲线及 10 位信号输出

在已构建的本地工作目录中运行。下例的 `ISO_SRC` 指向仓库的 `benchmarks/heic-iso`，`T01` 指向原始三通道对照。先生成两张 ICC 变体，然后分别选择线性 RGB16、PQ RGB10 和 HLG RGB10。生成器只接受经过布局检查的 T01，保留图像数据和增益图，改写主图 VUI、NCLX 与 ICC。两个变体共享 D50 适配的 sRGB 色度，C01 的伽马为 563/256，C02 使用 257 个采样点。它们是派生对照。

```bash
python3 "$ISO_SRC/fixtures/icc.py" "$T01" icc-inputs
for signal in linear pq hlg; do
    python3 native.py --arch x86_64 --channels 3 --signal "$signal" \
      --single-cpu 4 --parallel-cpus 0,1,3,4 --output "icc-$signal" \
      --photos icc-inputs/C0{1,2}.heic
done
```

ARM64 机器使用 `--arch aarch64 --single-cpu 1 --parallel-cpus 0,1` 和本地 SDK 路径。手机单通道用 `--channels 1`，与三通道组分开。按上文顺序验证反向对照时加 `--hdr10` 并选择 `--signal pq` 或 `--signal hlg`。直接调用 `run.py` 时信号输出要求同时指定 `--display-bt2020`。参考程序的自定义 ICC 对照限三通道共享相同的 curv 曲线。

非线性输出仍为每通道两个字节，低十位有效。计时包括从内存读取 HEIC 之后的容器解析、元数据读取、主辅图解码、ISO 合成、目标原色转换与信号量化。峰值 RSS 包含两个进程各自的完整输出。两端均原地转换 RGB16。逐字节对比底图、增益图、最终输出，并单独检查 Rust 单核与并行的一致性。NumPy 先抽查线性结果（容许 1 个码值），再从实际线性值独立计算并严格比较 RGB10。用 `cargo test -p heif-heic --features encode --test transfer --test encode_hdr` 验证真实文件写入，x265 和封装耗时不属于此处的解码基准。

### 单独验证 Grid 主图 ICC

在仓库根目录执行。需要 NumPy 和 Little CMS 2 动态库。给出带 ICC 的本地 HEIC 文件，脚本按参数顺序编号。每张图最多取 65,536 个均匀分布的像素。它把原始配置和未应用增益的 RGB 经管道交给 Little CMS，输出匿名 CSV，比较量化为线性 BT.2020 RGB16 后的逐通道绝对误差。转换失败时打印输入序号，最后以非零状态退出。脚本只报告误差，不能替代设备验收。不要发布底层探针的二进制输出，其中含有配置和像素。

```bash
cargo build --release --locked -p heif-heic --example icc-probes
python3 benchmarks/heic-iso/check-icc.py /path/to/photos/*.heic
```
