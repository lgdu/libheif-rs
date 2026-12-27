# P18.2　批量 Grid、透明分块与独立增益图

在 Linux x86-64 上用 libheif 1.23.7 和 Rust 提交 `a7ed536` 对照。两端读取 [46 份 Grid 和 tili](p18/grid.csv) 的画布尺寸、Alpha 标记、平面位深和可见字节全部相同。另有 [8 份 ISO 增益图](p18/grid-gain.csv)，两端解码底图与增益图的宽字 RGBA 摘要全部相同。两类结果均为合成夹具。稳定版仍导出 466 个 `heif_*` 符号。

## C 批量写入

[heif_context_encode_grid](../crates/heif-capi/src/encode/derived.rs) 的 AV1、HEVC 路径接受仅含可见像素的尾块。输入按行排列，首块确定完整尺寸，末块确定最右列宽和最下行高。整列、整行必须一致，禁止扩大边缘或缩小内部块。每个平面按自己的采样间距重复末列和末行，补边计入上下文预算，调用者的图像保持原样。

等尺寸输入沿用原版逐块方向属性。有可见尾块时先按原始坐标组装、裁去补边，再应用画布方向。每个颜色块可以携带独立位深的单色 Alpha，所有块的蒙版精度和预乘关系必须相同。逐块 `prem` 不设置画布级预乘标记。错误尺寸、缺少蒙版、混合 Alpha 精度、空指针四种失败均验证了上下文不发布半成品，调用者可以直接重试。

| 对照 | 文件数 | 检查 |
| --- | ---: | --- |
| Rust 批量可见尾块 | 10 | 4:4:4 的颜色/Alpha 位深分别为 8/10、10/12、12/10、10/10，另含 4:2:0 的 10/10 |
| Rust 逐块手工补边 | 10 | 独立的客户端按平面补边，重新编码 |
| 原版逐块手工补边 | 10 | 同一 C++ 可执行文件换动态库，含 6 份异位深 Alpha |
| Rust 高层 Grid 与实验 tili | 12 | 同一批颜色和 Alpha 平面，两种目录各 6 份 |
| 原版实验 tili | 4 | 直通及预乘输入，写出均丢失 Alpha |

每行均含 AVIF 和 HEIC。读取端设置解码线程上限 1 和 4，结果逐字节比对。CSV 中 SHA-256 覆盖尺寸、标记、平面描述与数据，跳过内存行尾的填充。前 30 份还以独立公式逐样本重建原始图像，含 123×119 的 59×55 尾块、方向 6 的 119×123 输出，以及 65×65 的 1×1 尾块。全部无损恢复。Rust 批量文件与原版逐块对照相差 −1 至 +8 字节。奇数 4:2:0 AVIF 用于检验 C 接口互读，Rust 高层 AVIF 平面接口仍要求 4:2:0 画布两轴均为偶数。

### 原版的两项写入差异

1. [10 份非等尺寸输入](p18/grid-reference.csv)直接调用原版批量接口均返回成功，但它用首块尺寸乘行列数得到 128×128，实际图块无法覆盖。原版自身解码失败，错误为 `2/118`。Rust 在打开时以 `2/0` 拒绝。这 10 份单独计数。
2. 原版实验 `tili` 写入丢失 4 份 8 位输入的透明度。两端读回均无 Alpha，表中 `input_alpha` 为 8，`stored_alpha` 为 0。Rust 高层写出的 6 份透明 `tili` 均可由原版实验构建读回。按块号 3、0、2、1、3 读取，包含完整补边区并验证复读。这里的互读一致指同一落盘文件，不代表原版保留了输入的透明度。

## Rust 高层接口

- [encode_tiled_planar 和 encode_tiled_planar_with_alpha](../crates/native/grid_encode/planar.rs) 支持整幅平面数据并行分块。[GridEncoder::finish_tiled](../crates/native/grid_builder.rs) 可复用逐块提交的编码结果，与普通 Grid 共用输入。测试比较了乱序提交的可见尾块和双工作线程整幅编码的文件字节。实验 `tili` 要求同一目录内的编码模板相同，颜色、单色蒙版的块布局相同。此处只验证二维、按块读取。
- [encode_iso_gain_map_grids](../crates/native/gain_encode.rs) 允许底图、增益和 Alpha 使用各自的分块尺寸。底图和 Alpha 共用画布变换，增益图有独立的裁剪、旋转和镜像序列。先按存储尺寸校验每层数据，再按显示尺寸校验比例。三通道增益支持非整数缩放，要求显示宽高比一致，未引入横纵比例不同的拉伸。增益纹理仍为 8 位。已有 `encode_iso_gain_map_tiled` 也支持非整除尾块。
- [独立分块测试](../crates/native/gain_encode/tests.rs) 使用 185×125 底图（2×2）、123×83 三通道增益（1×2）和 10 或 12 位 Alpha（3×1）。两层从不同起点裁剪、旋转 90°，显示为 120×180 和 80×120。核对 `tmap` 两个 `dimg` 的顺序、`auxl`、三组行列数、原始蒙版和增益像素。BT.2020 备用色域合成与独立旋转后的整图对照在 1、4 线程下线性 RGBA16 逐字节相同。
- 另测 132×130 的 10 位 PQ、HLG 底图，使用 66×65 的单通道反向增益和 12 位预乘 Alpha。双线程解码的增益样本及线性 RGBA16 与整图对照相同。原版 C 客户端检查两幅组成图像的尺寸、输出位深及 FNV-1a 64 位摘要。线性光合成比较在 Rust 侧完成。

下面的函数把含独立 Alpha 的 AVIF 平面输入写成实验分块图。启用 `heif-avif` 的 `encode` 功能。HEIC 将包名换为 `heif_heic` 即可。两个编码线程分给两个分块任务。末列和末行无需调用方补齐。

```rust
use heif_avif::{AlphaImage, EncodeError, EncodeMode, GridEncodeOptions, encode_tiled_planar_with_alpha};

pub fn write_tiles(input: &AlphaImage) -> Result<Vec<u8>, EncodeError> {
    let options = GridEncodeOptions {
        tile_size: (64, 64),
        color: EncodeMode::Lossless,
        threads: 2,
        tile_workers: 2,
        ..Default::default()
    };
    encode_tiled_planar_with_alpha(input, options, Default::default())
}
```

## 复现

准备 libheif 1.23.7 稳定、实验构建的安装目录，分别记为 `PREFIX` 和 `EXPERIMENTAL`。两端须具备 8/10/12 位编码器。运行[重放脚本](../benchmarks/c-api/p182_grid.py)时，它会验证动态库加载路径和实验符号，再使用同一份 [C++ 客户端](../benchmarks/c-api/p182_grid.cc)逐文件切换读取端。ISO 层复用 [P16.2 客户端](../benchmarks/c-api/p162_gain.c)，原版透明分块写入复用 [P17.2 客户端](../benchmarks/c-api/p172_images.cc)。

```sh
work="$PWD/target/p182"
mkdir -p "$work/samples" "$work/stable"
cargo build --locked -p heif-capi
cp "${CARGO_TARGET_DIR:-target}/debug/libheif.so" "$work/stable/libheif.so.1"
HEIF_P18_GRID_OUTPUT="$work/samples" cargo test --locked \
  -p heif-avif -p heif-heic --features encode --lib p182
cargo test --locked -p heif-avif -p heif-heic --features encode \
  --test gain --test encode_gain
python3 -B benchmarks/c-api/p182_grid.py --prefix "$PREFIX" \
  --experimental "$EXPERIMENTAL" --rust "$work/stable/libheif.so.1" \
  --samples "$work/samples" --output "$work/results"
```
