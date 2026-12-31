# Apple HEIC HDR 基准

用于本地 Linux x86-64。每张图在两个实现中分别解码为主图 RGB8、带方向的增益图 Y8 和线性 RGB16。三种输出均逐字节一致、尺寸及 XMP headroom 相同才开始计分。只对从完整文件已在内存中到 HDR 可用的路径计时。原版 libheif 1.23.7 没有内置 Apple HDR 合成接口，A 以公开 API 取得 RGB8、Y8 和关联 XMP 后调用 C++ 合成器，D 使用 heif-heic 的 decode_hdr_with_threads 和 libde265-rs。两端使用相同的 RGB16 缩放、插值与传递函数。

## 输入与测量

仅使用有权处理的 HEIC 文件。适用输入为不带 Alpha 的 8 位 HEVC Grid 主图，sRGB 传递曲线，带有 Apple HDRGainMap 0.2.0.0 的 HEVC 单通道 8 位增益图。方向变换后增益图须为主图宽高的一半。C++ 参考程序按这批相机输出的 XMP 元素格式读取显式 headroom，其他变体可能无法进入对照。输出沿用原色，按小端交织 RGB16 存储，有效线性值为样本值 × headroom / 65535。无跨色域转换、HDR 到 SDR 映射或显示渲染。

计分采用每端每图预热 2 次，再按 A/D、D/A 交替执行 12 轮。每次启动独立进程，从 wait4 读取 ru_maxrss。原图、解码器、运行库、所有中间缓冲和完整输出均在内存统计内。两端的全局初始化、文件读入、校验与像素导出不计时。单核关闭原版图块并行。四核保留原版最多四块并发，C++ 在解码后使用四个合成线程。Rust 给两张图依次使用同一个线程预算，直接在主图图块任务内合成。每个独立码流向解码器请求一个线程。详情见[验收记录](../../docs/heic-hdr.zh-CN.md)。

大图内存策略受 Linux 透明大页配置影响。复测时记录 `cat /sys/kernel/mm/transparent_hugepage/enabled` 的结果，本轮为 `madvise`。无需修改系统设置。两端都写满 RGB16，进程 RSS 统计包含整个输出。诊断程序和改变插值的对照不参与正式计分。

## 构建

需要 Git、curl、CMake、GNU make、GCC/G++、pkg-config、binutils、Rust 1.85+、Python 3.11+、NumPy、x265、dav1d、libaom 开发包与 FFmpeg。从项目根目录开始，将实际工具和构建产物放在 Git 忽略的 target 目录。下面使用新的构建目录，已有相同依赖可复用。

```bash
set -eu
export RUSTUP_TOOLCHAIN=1.85.0
root=$PWD
mkdir -p target/hdr-stack target/de265-compare
sdk=libde265-rs-0.1.2-linux-x86_64-gnu-sdk.tar.gz
curl -fsSL --retry 3 "https://github.com/lgdu/libde265-rs/releases/download/v0.1.2/$sdk" \
  -o "target/$sdk"
echo "dcfaee946db0e0bc428300e990da009edb6b81cccef76c3a73b21a01ccfd5233  target/$sdk" | sha256sum -c -
mkdir -p target/hdr-stack/sdk
tar -xzf "target/$sdk" -C target/hdr-stack/sdk --strip-components=1
cp -R benchmarks/heic-hdr/upstream target/de265-compare/
cp -R benchmarks/heic-hdr/src benchmarks/heic-hdr/*.cc benchmarks/heic-hdr/*.sh benchmarks/heic-hdr/*.py target/hdr-stack/
cargo fetch --locked --manifest-path target/hdr-stack/src/Cargo.toml
(
  cd target/de265-compare/upstream
  git clone https://github.com/lgdu/libheif-rs.git checkout
  git -C checkout checkout --detach 6f3b2159a4eb0cfe2423c20897a951d99bd9f57c
  bash build-release.sh
  bash build-heif.sh
  export LD_LIBRARY_PATH="$PWD/de265-install/lib"
  python3 check-release.py
)
cd target/hdr-stack
export UPSTREAM="$root/target/de265-compare/upstream"
bash build.sh
bench="$UPSTREAM/checkout/target/libheif-bench"
python3 "$root/benchmarks/heic-public/heic_meter.py" "$UPSTREAM/de265-install" \
  "$bench/build" "$PWD/cargo" "$PWD/meter" --apple --headers "$bench/install/include"
```

## 复测

保持照片顺序和 CPU 亲和性一致。选择在本机可用的四个逻辑 CPU，下面的 4、0,1,3,4 是本次测量使用的编号。每次指定新输出目录。若 Python 临时目录位于受限文件系统，可用 TMPDIR 选择足够的本地临时空间。逐字节对照使用未命名临时文件，仅在校验时保存像素。结果以 P01、P02 等编号记录，无需上传图片。

```bash
taskset -pc $$
photos=(/path/to/photos/*.heic)
common=(--photos "${photos[@]}" --sdk "$PWD/sdk/lib" --upstream "$UPSTREAM")
python3 run.py "${common[@]}" --cpu 4 --output full-1
python3 run.py "${common[@]}" --parallel --cpu 0,1,3,4 --output full-4
for n in 1 4; do
  python3 "$root/benchmarks/heic-hdr/p20_layers.py" "${common[@]}" \
    --work "$PWD" --full "full-$n" --output "layers-$n"
done
python3 "$root/benchmarks/heic-hdr/p20_report.py" --work "$PWD" --output report
```

若有不匹配，脚本跳过该图的计时，对其余图完成测试后返回非零退出码。`pixels.csv` 记录验证状态，`trials.csv` 存储每轮时间 ns 与峰值 KiB。`summary.csv` 记录各图耗时中位数 ms、峰值最大值 MiB、加速比和内存降幅。可为 `run.py` 添加 `--ram-check`，仅在校验像素时使用内存临时文件。校验进程不参与峰值统计。

## 分开验收库自身和完整显示

P20 的两个门槛为库自身至少 2 倍加速和**完整显示进程**峰值至少降低 30%，逐张图同时判定。整体耗时只记录。独立探针对两端读取底图 RGB8 与增益图 Y8 的过程计时，核对两层像素和正式进程一致。两侧都不含 XMP 光照信息提取和外部 HDR 合成。单 CPU 从墙钟时间扣除 libde265 调用区间并集，四 CPU 从进程 CPU 时间扣除解码器 API 和其内部工作线程 CPU 时间。Rust 两次调用公开接口产生的重复解析计入自身耗时。解码器使用相同的未插桩发布文件。

`p20_report.py` 复核两种线程数的构建摘要、图层、HDR 像素和每轮顺序。`report/aggregate.csv` 只含分组统计，`report/decode.csv` 和 `report/trials.csv` 另含图号、尺寸及诊断值。内存的几何平均降幅为 1 减去各图峰值比的几何平均数。原图、像素摘要、环境和失败日志保留在本地。

拿到这三份 CSV 后，可从仓库根目录运行 `python3 benchmarks/heic-hdr/p20_report.py --verify report`。该命令只读本地报表，检查每组 12 轮的交替顺序、单核与四核的图号和尺寸，并重新计算计时、峰值、几何平均和逐图达标数。复算无需原图或编解码器。构建来源、图层与像素是否一致仍由生成报告时的本地检查确认。

在同一源码版本生成本地离线图表。只给 `--photos` 传入汇总后的 `decode.csv`，生成的 HTML 会包含图号、尺寸与测试数字，不读取原图。

```bash
python3 "$root/benchmarks/heic-public/view_p20.py" --photos report/decode.csv \
  --photo-revision "$(git -C "$root" rev-parse HEAD)" --output report/performance.html
```

## 计时外附加校验

第一条命令独立抽检参考程序，按归一化坐标在浮点域直接求双线性权重，涵盖四边。第二条命令统计合成结果中至少一个通道超过 SDR 参考白的像素。此处的峰值为最大通道强度，不能直接当成显示亮度。

```bash
ref=$PWD/../de265-compare/upstream
LD_LIBRARY_PATH="$ref/de265-install/lib:$ref/checkout/target/libheif-bench/install/lib" \
  python3 check-reference.py "${photos[@]}"
python3 highlights.py --pixels full-1/pixels.csv "${photos[@]}" > highlights.csv
```

### 旋转、镜像与较早的 Apple 增益图

`orientation.py` 针对半宽半高增益图，使用 NumPy、Pillow 和上面构建的两个工作进程。输入限定为方向 3、5 或 8，底图和增益图具有同样的属性顺序。只把按方向和 XMP 版本汇总的结果写入 CSV。参考程序的 `orientation` 输出含原图元数据和像素，脚本在本地管道内消费。

```bash
python3 orientation.py --reference bin/reference --rust bin/rust \
  --libheif "$ref/checkout/target/libheif-bench/install/lib" \
  --de265 "$ref/de265-install/lib" --sdk sdk/lib \
  "${rotated_photos[@]}" > p233-orientation.csv
```

先用原版分别打开与关闭方向变换，再按每一层的 HEIF 属性独立旋转和翻转。Exif 方向只用于核对。XMP 版本 65536 通过主图 Exif 中 Apple MakerNote 的 33 和 48 两个字段按 [Apple 公式](https://developer.apple.com/documentation/appkit/applying-apple-hdr-effect-to-your-photos)计算余量，版本 131072 使用增益图自己的 XMP。按像素中心用双精度重建线性 RGB16，允许每通道至多 1 个码值的差异。单线程和四线程的整张输出必须相同。
