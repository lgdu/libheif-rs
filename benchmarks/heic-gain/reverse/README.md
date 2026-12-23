# 10 位反向 HEIC 互操作校验

本目录的独立 Rust 程序调用 `encode_iso_gain_map` 生成八份合成文件。底图为 192×128 的线性 BT.2020 彩色渐变，余量 2 档。x265 4.1 以质量 90 写入有限范围 10 位 4:2:0 HEVC，传递函数分别为 PQ 和 HLG。另给一张 96×64 无损增益图，采用单通道或三通道，对应一组或三组参数。按底图原色或备用图 Display P3 原色应用增益，目标余量 0 档。所有输入均由程序合成，运行后仅保留校验结果。

先按父目录说明编译 `decode-original` 和 `decode-rust`，保留其运行环境。需要 Python 3、FFprobe 和启用 10 位支持的 x265。将 `SDK` 设为 libde265-rs 的动态库目录，`GAIN_WORK` 设为包含两端 `bin/` 目录的绝对路径。命令绑定逻辑 CPU 2，可改用当前机器可用的一个 CPU。

```bash
cargo build --release --offline --locked
taskset -c 2 python3 check.py --bin "$GAIN_WORK/bin" --sdk "$SDK" --output reverse.csv
```

脚本提取实际 HEVC 码流核对 VUI 与 SPS。x265 的 main10-intra 配置使用范围扩展标识 4，FFprobe 显示 Rext。每个程序均单线程运行，两端分别读取同一份 Rust 文件。元数据与已知输入逐字段比较，增益图与原始样本逐字节比较。其余输出按 RGB 通道统计解码器之间的不同码值数与最大绝对误差。校验包括底图、0 档备用图、1 档显示的线性 BT.2020、重新量化的 PQ 和 HLG。原版 libheif 与 libde265 负责文件和像素解码，ISO 合成及信号转换使用独立 C++ 对照。该步骤不计时。

`base_rgb10_*` 是原版解码的底图与压缩前目标 RGB10 的码值误差，含范围量化、4:2:0 降采样与有损编码。PSNR 以 1023 为峰值。其余误差列仅比较两套读取路径。
