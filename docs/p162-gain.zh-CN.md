# P16.2　独立分块的 HDR 底图和增益图

HEIC 和 AVIF 共用 [ISO 21496-1 编码接口](../crates/native/gain_encode.rs)。启用 encode 后，encode_iso_gain_map_tiled 接受底图、增益图、可选透明平面、编码选项、增益图的图块尺寸和并行工作线程数。底图沿用 IsoEncodeOptions 的 tile_size。原有接口也能单独将 10 位 PQ 或 HLG 底图分块，未分块的 HDR 输入沿用单个工作线程的限制。

- 底图和增益图各自划分。每个方向的块长为至少 64 的偶数，必须能整除相应画布。总线程预算为 1 至 64 个，图块工作线程为 1 至 4 个，且不能超过总预算。行优先的引用次序与实际完成次序无关。
- 每个工作线程只收集当前块所需的线性 RGB16 或增益数据。预乘时截取同一全图位置的覆盖率。在 PQ 或 HLG 编码之后、色度降采样之前做乘法。输出透明辅助图仍为一张独立的全尺寸单色图。
- 底图和增益图分别编码。封装使用已有图结构写入器，按显示尺寸检查比例、像素总量和展开后的引用数量。tmap 的两个输入依次为底图、增益图。该入口不支持非等尺寸的尾块或 10 位增益纹理写入。

## 对照结果

[48 份文件](p16/gain.csv)使用相同的 256×128 底图和 128×64 增益图。每种格式包含 SDR、PQ、HLG 三种底图，单通道和三通道增益图，有无 10 位预乘 Alpha，以及整图与分块两种布局。分块时底图为 2×2，增益图为 2×1。

1. 同一个[上游头文件 C 客户端](../benchmarks/c-api/p162_gain.c)分别加载原版 1.23.7 和 Rust 库。按 tmap 的 dimg 获取两幅图，宽字 RGBA 输出尺寸、位深和可见字节 FNV-1a 64 位摘要在两端一致。每一对分块和整图的同类输出也相同。表中的位深是解码输出位深。
2. [Rust 测试](../crates/native/gain_encode/tests.rs)检查无损增益图的每个样本、主图图块数和线性 RGB16 或 RGBA16 合成结果。24 对分块和整图的合成结果逐字节相同。10 位底图的无损指对量化后的 4:2:0 编码。原版验证的是组成图像，线性光合成使用 Rust 独立对照。
3. HdrImage::to_srgb8 增加显式的 SDR 显示映射。调用方传入渲染结果的原色。Clip 在参考白处截断，Reinhard 根据白点和线性亮度调整三个通道的公共增益。两者均输出全范围 RGB8。该选择与 C 接口的 convert_hdr_to_8bit 降位深选项分开，未更改默认解码行为。

## 复验

```sh
mkdir -p "$WORK/hdr"
HEIF_P16_OUTPUT="$WORK/hdr" cargo test --locked -p heif-avif -p heif-heic \
  --features encode --lib encoder::gain::tests
cargo test --locked -p heif-avif -p heif-heic --features encode --lib hdr::output::sdr
cc -I"$PREFIX/include" benchmarks/c-api/p162_gain.c -L"$PREFIX/lib" -lheif -o "$WORK/inspect"
(
  cd "$WORK/hdr"
  export LC_ALL=C
  LD_LIBRARY_PATH="$PREFIX/lib:$LD_LIBRARY_PATH" ../inspect *.avif *.heic > ../original.csv
  LD_LIBRARY_PATH="$RUST_LIB_DIR:$LD_LIBRARY_PATH" ../inspect *.avif *.heic > ../rust.csv
  cmp ../original.csv ../rust.csv
)
```
