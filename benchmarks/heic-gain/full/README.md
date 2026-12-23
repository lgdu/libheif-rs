# 全分辨率 ISO 增益图重编码核验

本组检查文件大小、元数据、解码一致性和像素误差，不用于计时。将本目录放在仓库的 `benchmarks/heic-gain/full/`，先按上层说明构建 `decode-original` 和 `decode-rust`。需要 Python 3、NumPy 和支持 8 位的 x265 4.1。以下命令在仓库根目录执行。给出本地文件的绝对路径。原图、解码中间结果和输出 HEIC 不必与脚本一起发布。

```bash
export P17=/path/to/phone.heic
export T01=/path/to/three-channel.heic
export GAIN_WORK="$PWD/target/gain-encode"
export SDK=/path/to/libde265-rs/target/de265/lib
up="$PWD/target/de265-compare/upstream"
export LD_LIBRARY_PATH="$up/checkout/target/libheif-bench/install/lib:$up/de265-install/lib:$(pkg-config --variable=libdir x265)"
taskset -c 2 bash benchmarks/heic-gain/full/final.sh >full-quality.csv
```

- P17 是 3024×4032 的 Display P3 手机来源样例，单通道 1512×2016。T01 是 3840×2160 的 sRGB 对照图，三通道 1920×1080。两个输入都是 8 位正向图。脚本核对尺寸、原色、参数组数、主图位深和传递函数。P17 在 D65 下先按 sRGB 曲线线性化，变换 P3 到 sRGB 的原色矩阵，再裁剪、施加 sRGB 传递函数并量化为 RGB8。统计超出 sRGB 的通道分量数。T01 无需转换。
- 解码底图和增益图时均应用图像自身的方向。保留 `IsoGainMapMetadata` 数值、曲线和原始的 Y8 或 RGB8 增益纹理，不重新估计增益。底图写成一块 HEVC 图块的 Grid，备用图使用编码器默认 NCLX。按底图与增益图的质量组合写 Q90/Q90、Q80/Q80、Q90/无损。只对增益图无损的情况，回读纹理必须与输入逐字节相同。
- 对每张输出，分别使用原版 libheif、libde265 和独立 C++ 合成程序，以及 Rust 和 libde265-rs 的实现校验。分别比较 `rgb`、`map`、`display-hdr` 的全部字节。C++ 和 Rust 命令行的浮点文本格式不同，`meta_text_equal` 记录原始文本相等性，`meta_binary64_equal` 将两端的项目编号、参数和标记按相同的二进制 64 位浮点格式序列化后比较全部字节。比较源图时忽略重新分配的三个项目编号，单独校验写入后读出的所有曲线参数。
- `rgb8` 的误差以编码器接收的 sRGB 数据为参考，`gain8` 比较增益图的原始采样。两者满量程为 255。`hdr16` 比较原图和重编码图分别合成后的线性 BT.2020 RGB16，显示余量为 1 档，满量程 65535。这个误差包含 P17 色域转换裁剪的影响。MAE 和 PSNR 在全部像素、全部通道分量上计算。零误差标为 `inf`。
- 源文件包含的缩略图、拍摄元数据、其他辅助图和原始图块结构可能未保留，文件大小不能视作同一内容的纯压缩效率比较。
