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
git clone https://github.com/lgdu/libde265-rs.git ../libde265-rs
git -C ../libde265-rs checkout --detach 89767a9ef380b480f34fd1abb15bbbe7db4f7ecd
unset CARGO_TARGET_DIR
(cd ../libde265-rs && sh tools/build-c-api.sh)
mkdir -p target/hdr-stack target/de265-compare
cp -R benchmarks/heic-hdr/upstream target/de265-compare/
cp -R benchmarks/heic-hdr/src benchmarks/heic-hdr/*.cc benchmarks/heic-hdr/*.sh benchmarks/heic-hdr/*.py target/hdr-stack/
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
bash build.sh
```

## 复测

保持照片顺序和 CPU 亲和性一致。选择在本机可用的四个逻辑 CPU，下面的 4、0,1,3,4 是本次测量使用的编号。每次指定新输出目录。若 Python 临时目录位于受限文件系统，可用 TMPDIR 选择足够的本地临时空间。逐字节对照使用未命名临时文件，仅在校验时保存像素。结果以 P01、P02 等编号记录，无需上传图片。

```bash
taskset -pc $$
photos=(/path/to/photos/*.heic)
python3 run.py --cpu 4 --output single --photos "${photos[@]}"
python3 run.py --parallel --cpu 0,1,3,4 --output parallel --photos "${photos[@]}"
python3 audit.py single parallel
```

若有不匹配，脚本跳过该图的计时，对其余图完成测试后返回非零退出码。pixels.csv 记录验证状态，trials.csv 存储每轮时间 ns 与峰值 KiB。summary.csv 记录各图耗时中位数 ms、峰值最大值 MiB、加速比和内存降幅。达到 2× 加速和 30% 降幅须同一张图两项同时通过。失败日志有可能包含错误环境信息，请在本地复核再分享。

## 计时外附加校验

第一条命令独立抽检参考程序，按归一化坐标在浮点域直接求双线性权重，涵盖四边。第二条命令统计合成结果中至少一个通道超过 SDR 参考白的像素。此处的峰值为最大通道强度，不能直接当成显示亮度。

```bash
ref=$PWD/../de265-compare/upstream
LD_LIBRARY_PATH="$ref/de265-install/lib:$ref/checkout/target/libheif-bench/install/lib" \
  python3 check-reference.py "${photos[@]}"
python3 highlights.py --pixels single/pixels.csv "${photos[@]}" > highlights.csv
```
