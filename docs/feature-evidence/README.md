# 功能复核的本机对照

[返回功能复核](../feature-audit.zh-CN.md) · [HEVC 配置 F021](../compatibility.zh-CN.md#f021) · [4:4:4 解码 F059](../compatibility.zh-CN.md#f059)

P24.0 在 Linux x86-64 复查 [7ba07b5](https://github.com/lgdu/libheif-rs/tree/7ba07b5e4512c1c9d376b8cc113d79320ceb7cc5) 的未修改编解码代码。对照使用 libheif 1.23.7、libde265 1.1.3、[libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/tree/v0.1.2)、x265 4.1 和 FFmpeg 7.1.5。

**P24 复测。** 普通 4:4:4 的解码器差异和 [独立色彩平面 SPS](#独立色彩平面) 分开验收。Linux x86-64 与 ARM64 在 [P23.5 的 2,160 行对照](../p23/p235-quality.csv)上使用 x265 3.5，摘要见 [P24 双架构复测](../p24/p23-pair.csv) 的 `p235-quality` 行。开发机另用 x265 4.1，在不链接 libheif 的情况下重放下文的 120 组量化实验，[逐组结果](heic444-qp.csv)与 P24.0 逐字节相同。两个实验均按实际编码器重建的平面比较。

## HEIC 4:4:4 的低质量色差

先固定原版 libde265，检查两套 libheif 解出的原生平面。然后用相同参数直接调用 x265，确认 Annex B 负载逐字节相同，再以编码器重建的可见平面为参照。对照的是有损编码后的重建结果，原始输入不参与相等判定。

| 解码器 | 与 x265 重建不同的设置 | 按码流去重后 | Y 不同 | U 不同 | V 不同 |
| --- | ---: | ---: | ---: | ---: | ---: |
| libde265 1.1.3 | 42/120 | 27/72 | 0 | 36 | 42 |
| libde265-rs 0.1.2 | 0/120 | 0/72 | 0 | 0 | 0 |
| FFmpeg 7.1.5 | 30/120 | 17/72 | 4 | 24 | 30 |

[汇总与原始报告摘要](heic444-quality.csv)按 5×3 和 129×97、渐变与噪声、8/10/12 位及 Q0 与 Q15–23 组合。Y、U、V 列按设置计数，同一组可以有多个通道不同。相邻质量可能产生相同码流，按 Annex B 字节去重后有 72 条。固定后端时两套 libheif 的 120 组输出都相同。

本轮 [2,160 行对照](../p23/p235-quality.csv)的所有码流摘要、通道差异数和首个差异位置与 P23 一致。链接指向 P23 原表，该表使用 x265 3.5 和 FFmpeg 6.1.1。将 P23 表中两处工具版本名换成本轮版本后，整表 SHA-256 与实测文件相同，逐行核对由[矩阵测试](../../tools/compatibility/test_feature_audit.py)完成。原版 libde265 的差异集中在色度。此前[独立诊断](../p6-pixels-p7.zh-CN.md)还核对了色度量化参数。下文的临时实验不参与这组正式库对比。

复现时按 [P23 环境](../p23.zh-CN.md)准备依赖，将带有 `libde265.so.0` 的 libde265-rs 0.1.2 目录设为 `P235_DE265_RS`，执行 `bash benchmarks/c-api/p235/run.sh`。[对照程序](../../benchmarks/c-api/p235/quality.py)核实动态库解析路径，输出的 `p235-quality.csv` 含六种比较。原版 libde265 对 x265 重建使用 `x265-版本` 行，Rust 后端对重建使用 `rs-vs-x265`，FFmpeg 对重建使用 `ffmpeg-vs-x265`。仅写 `libde265-rs` 的行比较的是两个解码器。

### 绕过 libheif 的直接对照

用[同一个 C++ 客户端](../../benchmarks/c-api/heic444/decode.cc)把 Annex B 码流直接送入解码器，比较可见范围的 Y、U、V。程序没有链接 libheif。先按 SHA-256 核对每条输入与上文的输入相同，再核对每个通道的差异数、最大误差和第一个差异位置。取[逐组结果](heic444-qp.csv)与 x265 重建比较。

| 色度输入索引的最大值 | 设置数 | 原版 1.1.3 不同 | 只加日志不同 | 映射上限改为 51 后不同 | libde265-rs 0.1.2 不同 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 48 至 51 | 78 | 0 | 0 | 0 | 0 |
| 52、53 或 57 | 42 | 42 | 42 | 0 | 0 |

这对应已报告的 [strukturag/libde265 #553](https://github.com/strukturag/libde265/issues/553)。[原版 1.1.3](https://github.com/strukturag/libde265/blob/v1.1.3/libde265/transform.cc#L153-L173)对非 4:2:0 直接使用最高到 57 的输入索引。[Rust 后端](https://github.com/lgdu/libde265-rs/blob/v0.1.2/crates/de265-core/src/recon/transform.rs#L7-L19)先将映射值限制到 51，再加位深偏移。这里的 51 是色度量化映射上限，与用户指定的编码质量 Q 属于不同的参数。

实验在临时目录编译两种运行模式共用的 1.1.3 副本。仅记录索引时，它与正式库的全部像素一致。开启上限后，两种模式每次读取的索引顺序和值仍相同，只有映射值改变。8、10、12 位各有 14 组差异，开启上限后全部消失。这个结果解释了本批原版 libde265 的色度差异，未对 FFmpeg 的差异或所有 HEIC 文件作同样推断。正式库和发布构建不包含诊断修改。

复跑需 Linux、CMake、C/C++ 编译器、pkg-config、x265 4.1 开发库、Python 与 NumPy，以及[原版源码包](https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz)和两份正式动态库。[脚本](../../benchmarks/c-api/heic444/run.py)会检查源码包摘要、实际加载路径与输入码流摘要。两端对外报告的 ABI 版本号相同，需分别指定库文件。

```sh
python3 benchmarks/c-api/heic444/run.py \
  --archive "$LIBDE265_ARCHIVE" \
  --de265 "$DE265_PREFIX/lib/libde265.so.0" \
  --de265-rs "$P235_DE265_RS/libde265.so.0" \
  --report target/heic444-qp.csv
cmp target/heic444-qp.csv docs/feature-evidence/heic444-qp.csv
```

## 普通全尺寸色度

在相同测试二进制上用 `LD_LIBRARY_PATH` 分别选择两个后端，并用 `ldd` 核对实际库路径。[测试明细](heic444.csv)中每端有 4 个解码与裁剪测试通过，包含全尺寸色度、12 位原生与 RGB、奇数坐标以及高位深裁剪。常规输出覆盖范围还见 [8/10 位](../p6-native.zh-CN.md)和 [12 位](../p6-12bit.zh-CN.md)对照。

### 公开图像与双后端

[同一 C 客户端](../../benchmarks/c-api/client.c)使用三种组合，依次为原版 libheif 和 libde265、Rust 封装和 libde265、Rust 封装和 libde265-rs。用 `ldd` 校验解析到的库文件，同时核对 ABI 版本。Rust 封装使用 [check.sh](../../benchmarks/c-api/check.sh) 的对照构建，匹配参考构建的 SharpYUV 设置。

- [公开样本回放](public.csv)覆盖 106 份 HEIC 和 251 份 AVIF。两种 Rust 组合对原版均为 350 份主图的像素与元数据匹配、6 份双方拒绝、1 份 AVIF 仅 Rust 解出。HEIC 为 103 份通过、3 份共同拒绝。两次各 119 帧动画及 87 组 HEIC 高位深输出一致。AVIF 使用 dav1d。四份结果文件分别与仓库中对应报告逐字节一致，表内只保存整表摘要和条数。
- 从[原生布局](../c-planes.csv)选择 YCbCr 4:4:4 主图（`0/3`），得到 7 份 8 位和 1 份 10 位。仅看首选色彩空间会遗漏 5 份。逐图核验公开清单的 SHA-256，再比较[9 种输出](heic444-public.csv)的首选值、可见尺寸、位深、预乘标志及各通道摘要。只替换 libheif、只替换解码器或同时替换，两两对比均为 **72/72 组一致**。此处为 8 份文件乘以 9 种请求，和上文的 72 条去重码流分别统计。这批文件没有复现前述低质量色差。

准备[公开语料](../../benchmarks/heic-public/samples.csv)，运行 C 客户端检查后，指定两份 libde265 动态库文件即可[复跑这 8 份](../../benchmarks/c-api/heic444_public.py)。

```sh
python3 benchmarks/c-api/heic444_public.py \
  --work "${C_API_WORK:-target/c-api}" \
  --de265 "$DE265_PREFIX/lib/libde265.so.0" \
  --de265-rs "$P235_DE265_RS/libde265.so.0" \
  --report target/heic444-public.csv
```

全量使用 [compare.py](../../benchmarks/c-api/compare.py) 的主图比较、[extended.public](../../benchmarks/c-api/extended.py) 的动画读取与 [wide](../../benchmarks/c-api/rs_decoder_compare.py) 的高位深检查。两个后端在隔离的动态库搜索目录中运行。这里的重跑覆盖动态库，未重新构建 SDK。

## 独立色彩平面

P24.0 在[旧版 heif-core](https://github.com/lgdu/libheif-rs/blob/7ba07b5e4512c1c9d376b8cc113d79320ceb7cc5/crates/heif-core/src/hevc_sps.rs#L129)中遇到 `separate_colour_plane_flag=1` 就拒绝。[原有用例](../../crates/heif-heic/tests/decode.rs#L559)只更改普通 4:4:4 的 SPS 标志，可以检查拒绝行为，无法判断三个独立平面的重建能力。

P24 将两步分开。[配置解析](../../crates/heif-core/src/hevc_sps.rs#L134)保留标志并计算正确尺寸。[像素解码适配器](../../crates/heif-heic/src/hevc.rs#L93)在向当前后端提交前返回不支持，避免把三张独立单色平面当成三帧。[libde265-rs 0.1.2 的重建路径](https://github.com/lgdu/libde265-rs/blob/v0.1.2/crates/de265-core/src/recon/mod.rs#L1297)仍有单独限制。

[构造和检查程序](../../benchmarks/c-api/p24/planes.py)组合三份单色压缩负载，用 FFmpeg 核对头字段和三个平面 ID，覆盖 8、10、12 位、有无裁剪和三种 NAL 长度。[18 份结果](../p24/p24-separate.csv)中，两套容器库均能读取配置。原版 libheif 1.23.7 搭配 libde265 1.1.3 有 12 份返回 `2/0`，6 份返回成功但可见平面未全部匹配。Rust 解码接口 18 份均返回 `4/0`。F021 的通过条件只包含配置解析，不能据此宣称已能解码这种图像。

## P23.5 本机复跑

复跑 [P23.5 对照脚本](../../benchmarks/c-api/p235/run.sh)中的 41 张表、6,618 条记录。[逐表结果](p235-local.csv)按文件记录历史和本机 SHA-256、变化行数及变化列。35 张表逐字节相同，以下 6 张有变化。表内包含预期拒绝和已知行为差异。“与上次相同”只表示结果可复现。

| 对照 | 变化行 | 本轮观察 |
| --- | ---: | --- |
| [有界输入](x86_64/p235-bounded.csv) | 8 | 首次读取量、单次读取量或发生读取的调用次数改变。两次运行各 6,144 帧全部匹配。 |
| [相机参数](x86_64/p235-camera.csv) | 32 | 只有两列浮点误差变化。保留参数的最大误差从 2.842×10⁻¹⁴ 变为 3.326×10⁻¹⁴ 像素，坐标轴最大误差均为 4.901×10⁻⁷ 像素。 |
| [并行透明图](x86_64/p235-parallel-alpha.csv) | 9 | 变化限于原版并行输出的标志集合。串行与 Rust 的结果、像素摘要和状态码未变。 |
| [线程池](x86_64/p235-pools.csv) | 5 | 变化限于运行中采到的任务数。结果、实例创建与释放计数未变。 |
| [4:4:4 重建](heic444-quality.csv) | 720 | 只涉及两种版本名，每种各 360 行，见上表。 |
| [AV1 时间层](x86_64/p235-temporal.csv) | 8 | 帧摘要的变化限于时间层 1。各自和同一输入的 dav1d 逐字节一致。 |

### AV1 时间层复验

[两次独立生成](av1-temporal.csv)固定 dav1d 1.5.1、Rust 读取端和 [64×64 的四帧生成器](../../benchmarks/c-api/p235/temporal.c)，切换 libaom 构建。3.8.2 的时序表与 [P23 记录](../p23/p235-temporal.csv)完全相同，3.12.1 与[本机记录](x86_64/p235-temporal.csv)完全相同。两份 OBU 的 SHA-256 不同。两次各有 24 次[按序号选帧](../../benchmarks/c-api/p235/temporal.rs)和 24 项[预览](../p23/p235-preview.csv)检查，均满足[对照脚本](../../benchmarks/c-api/p235/temporal.py)中各自的预期。前者包括双操作点、两种序列头位置和 1/4 线程，后者包含预期的严格模式拒绝。这个对照仅使用一个空间层，不能证明 [F020](../compatibility.zh-CN.md#f020) 的联合分层已完成。

复现时分别将生成器链接到 [libaom 3.8.2](https://storage.googleapis.com/aom-releases/libaom-3.8.2.tar.gz) 的静态库（通用 CPU、关闭解码器）及 3.12.1 的系统库，保持同一 dav1d。两次运行同一 `temporal-rs` 和 `temporal.py`，比较 `temporal.obu`、`p235-temporal.csv` 和 `p235-preview.csv`。只替换生成器，Rust 库与原版 libheif 的依赖不变。

## 复核边界

P24.0 本机复核只重跑 Linux x86-64。使用[条件测试脚本](../../tools/compatibility/conditional.sh)复跑 1,558 项常规和 79 项条件 Rust 测试，全部通过。[条件用例](../p23/conditional-x86_64.csv)的名称和结果与本机重跑逐项相同。基准工具 80 项测试通过。C/C++ 客户端在原版与 Rust 动态库上均通过，466 个导出匹配，Go 与 Node 绑定检查通过。ARM64 采用 [P23 已有报告](../p23/p23-pair.csv)，没有进行实体设备或显示仪器验证。
