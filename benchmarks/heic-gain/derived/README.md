# 从同一场景的 SDR 与 HDR 配对生成增益图

在仓库根目录执行。沿用上层基准已构建的 `decode-original`、`decode-rust` 和两套 libde265 动态库。需要 Python 3、NumPy 和 x265 4.1。环境变量 P17 和 T01 指向对应的本地 HEIC 输入。中间像素和生成的 HEIC 仅在本次临时目录内使用。

```bash
export P17=/path/to/phone.heic
export T01=/path/to/three-channel.heic
export GAIN_WORK="$PWD/target/gain-encode"
export SDK=/path/to/libde265-rs/target/de265/lib
up="$PWD/target/de265-compare/upstream"
export LD_LIBRARY_PATH="$up/checkout/target/libheif-bench/install/lib:$up/de265-install/lib:$(pkg-config --variable=libdir x265)"
taskset -c 2 bash benchmarks/heic-gain/derived/final.sh >derived.csv
```

1. 在原始分辨率按显示方向解码。将 P17 底图从 Display P3 转为 sRGB，超出色域的线性分量裁剪后量化为 RGB8。T01 底图已是 sRGB。按原文件的 ISO 增益参数把两张输入分别合成为相同 sRGB 原色的线性 RGB16，显示余量为 1 档，倍率 2。
2. 仅用这组配对像素调用 `derive_iso_gain_map`，按 2×2 区域均值推导宽高各一半的增益图。P17 用亮度单通道，T01 用独立 RGB 三通道。调用 `encode_iso_gain_map` 写入单图块 Q90 底图和无损增益图。检查回读参数与推导值相同。
3. 两套解码器分别回读每份文件，比较元数据数值、底图、增益采样和合成结果。浮点字段按二进制 64 位表示逐字节比较。另核对无损回读的增益图与所推导的采样值完全一致。原版解码配合独立 C++ 合成器。
4. `linear_srgb16` 以配对中的 HDR 图为目标。`linear_bt2020_16` 直接以原文件合成到 BT.2020 的结果为参考，包含 P17 经 sRGB 中转的色域损失。两组均为 1 档显示余量，PSNR 使用满量程 65,535，MAE 使用通道码值。底图和增益图满量程为 255。

这两组检验重建误差和文件互操作。HDR 目标取自原文件合成，不能代表独立测得的场景亮度。没有计时，也不纳入性能达标计数。
