# P20.4　AVIF HDR 分层解码与整进程峰值

[逐图结果](p20/perf/hdr-decode.csv) · [固定码流交叉复测](p20/perf/hdr-grid-cross.csv) · [2,880 条原始记录](p20/perf/hdr-trials.csv) · [构建摘要](p20/perf/hdr-builds.csv)

**三台机器的 102 组主测试全部通过。** 相对 libheif 1.23.7，库自身加速 2.33–6.64 倍，整进程峰值 RSS 降低 32.06%–52.19%。包括 HDR 合成的整体耗时只记录，实测为原版的 0.98–2.99 倍速度。每组在同一台机器上共享未经改动的 dav1d 1.5.1。普通 RGB8 使用[独立面板和另一份固定的 dav1d](p204-perf.zh-CN.md)。

## 按机器和逻辑 CPU 数复核

[托管双平台流程](https://github.com/lgdu/libheif-rs/actions/runs/52620187038)与自持 ARM64 使用 [8926b80](https://github.com/lgdu/libheif-rs/tree/8926b80d967cc1b7b239b6f0f0bb9f009f58a032)。每行是 17 个输入的最大和最小值。验收按各输入的未舍入数据独立进行。

| Linux | 逻辑 CPU | libheif 自身加速 | 整进程峰值降幅 | 整体解码加速 | 同时达标 |
|---|---:|---:|---:|---:|---:|
| 托管 x86-64 | 1 | 2.85–6.64× | 32.21%–48.24% | 1.12–1.87× | 17/17 |
| 托管 x86-64 | 4 | 2.68–6.56× | 32.06%–47.90% | 1.04–2.99× | 17/17 |
| 托管 ARM64 | 1 | 3.03–4.85× | 36.24%–52.18% | 1.08–2.21× | 17/17 |
| 托管 ARM64 | 2 | 2.33–4.85× | 34.73%–50.93% | 0.98–2.03× | 17/17 |
| 自持 ARM64 | 1 | 3.28–5.50× | 36.03%–51.67% | 1.11–2.18× | 17/17 |
| 自持 ARM64 | 2 | 3.25–5.48× | 34.30%–52.19% | 1.08–2.04× | 17/17 |

沿用[早期 HDR 基准](avif-hdr.zh-CN.md)的输入类型。10 份[公开文件](../benchmarks/avif-gain/public.json)覆盖 8 位和 10 位、单通道和三通道增益图。另有 4 份[官方透明 PQ 样本](../benchmarks/avif-gain/transparent.py)和 3 份重新编码的网格。S 是合成纹理，P 和 T 取自两张 HEIC 的裁切数据。P、T 不代表手机原生 AVIF。主测试比较 17 个输入在三台机器各两种 CPU 预算下的表现。

Q90 生成网格沿用历史设置。libaom 3.12.1 随编码线程预算产生不同的码流。主测试让生成和解码的 CPU 预算一致。另将两份码流交换解码预算，使**每份相同的码流都跑过单核和并行**。这 18 组交叉复测独立计数，全部通过。库自身加速 3.02–4.71 倍，峰值下降 32.89%–41.31%，整图为 0.99–1.54 倍速度。

主测试有 1 组整图耗时增加。托管 ARM64 的 S（2 CPU）从 5.776 ms 增至 5.906 ms，增加 2.3%。固定网格交叉复测有 1 组整图耗时增加。托管 ARM64 的 S（2 CPU）从 5.903 ms 增至 5.950 ms，增加 0.8%。整图耗时只作记录。[上轮结果](https://github.com/lgdu/libheif-rs/blob/25079d9006738039faa013d1331fb2c46dd33797/docs/p204-hdr.zh-CN.md)保留此前的耗时波动。

## 两组计时的边界

1. **libheif 自身。** 原版缺少对等的完整 ISO 合成入口，比较双方取得底图、可选 Alpha 和增益图的工作。[原版程序](../benchmarks/avif-gain/layers-self.cc)预先知道增益图 ID，分层计时无需外部解析或合成。[Rust 程序](../benchmarks/avif-gain/layers_self.rs)使用两个公开入口，重复解析、寻找关联的成本都计入。实际输出按位深核对可见 RGB、RGBA 和增益样本。单色在核对时才展开。
2. **扣除解码器。** 单 CPU 和无外层并行的调用，扣除 dav1d API 墙钟区间并集。并行 Grid 由多条工作线程同时做解码和像素转换，使用进程 CPU 时间扣除 API 内和解码器所建线程上的 CPU 时间。分配回调计入库自身。`clock` 分别为 `wall` 和 `process`。保留两种诊断比率。探针另行链接相同对象文件，核对实际使用的动态库及调用次数。
3. **整体时间和内存。** 独立的无探针进程从内存中的文件开始，到完整线性 BT.2020 RGB16 或 RGBA16 输出可用为止。两端都包含 1 挡余量的合成。原版用 C++ 参考合成器，Rust 调用自身合成入口。整个进程的 RSS 包含输入、动态库、解码器、临时缓冲区和全部输出像素，不扣除空进程开销。
4. **判定。** 每种程序交替顺序预热 2 次再测 12 次。耗时取中位数，RSS 取最大值。每一组同时满足原版自身耗时 ≥ Rust 的 2 倍和 Rust 峰值 × 10 ≤ 原版峰值 × 7 即通过。`overall_speedup` 只描述整体速度。每个实现、每轮的整图值和独立探针值并列放在一条记录中，不能从两个不同进程的计时相减推算编解码器开销。

## 改动和验证

- 优化 libheif-rs 的 AVX2、NEON 颜色转换、10 位 4:4:4 和 GBR 路径。全范围转换保留边缘舍入，宽字及 Alpha 图块直接写入目标行。按网格规模限制并行任务和同时驻留的缓冲区。
- Linux 上满足条件的 4:4:4 单图用 dav1d 公开分配接口，交由 Rust 持有三张源平面。解码器关闭后，随 RGB16 写入释放不再需要的完整页。遇到需要多个图面的码流会返回通用路径。未改变 dav1d 实现或构建。
- 对 [20 份固定码流](../benchmarks/avif-gain/p20_hdr_controls.csv)分别保留文件、图层和显示结果的 SHA-256。每次测量先核对元数据和像素，再开始计时。所有组合与对照相同。输出验证不表示已验证手机相册亮度。
- 最初[双平台测量](https://github.com/lgdu/libheif-rs/actions/runs/52596494491)托管 x86-64、ARM64 分别有 12/34 和 14/34 组同时通过。[首批向量优化](https://github.com/lgdu/libheif-rs/actions/runs/52597114186)后分别为 29/34 和 31/34。这些构建使用同一组主测试，交叉复测是在后续加入的。

## 复测

Linux x86-64 需要 AVX2 和四个可用逻辑 CPU，ARM64 需要 NEON 和两个逻辑 CPU。使用 Rust 1.85.0、CMake、C++ 编译器、Python 3.11 以上及 NumPy。依赖和输入保存在临时目录。用[手动流程](../.github/workflows/p20-hdr.yml)或运行以下命令。

```sh
export RUSTUP_TOOLCHAIN=1.85.0
work=$(mktemp -d)
bash benchmarks/avif-gain/p20_hdr.sh "$work"
python3 benchmarks/avif-gain/p20_hdr_report.py hosted-x86.json hosted-arm.json private-arm.json --output target/hdr-report
```

只核对仓库中已提交的数字时无需重新下载图片。以下[复算](../benchmarks/avif-gain/test_p20_hdr.py)直接读取每轮时钟、进程峰值和像素摘要。

```sh
python3 -m unittest discover -s benchmarks/avif-gain -p test_p20_hdr.py
python3 benchmarks/heic-public/view_p20.py --output target/p20.html
```
