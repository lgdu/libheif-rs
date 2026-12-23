# HEIC 和 AVIF 网格变换写入与 HDR 合成

`GridEncoder` 可以乱序接收带独立 Alpha 的原生图块。完成压缩后，可以为同一批图块写出多个显示版本。画布和每个子图块都可以分别指定 `clap`、`irot` 和 `imir`。已有压缩包时可以直接用 `heif_core` 封装。

## 提交透明图块

以下示例从右向左提交两个 96×96 的 AVIF 图块，画布为 180×96。第二块也可以只提供 84×96 个可见样本。示例使用 10 位 4:2:0、独立 12 位直通 Alpha 和无损编码。HEIC 使用 `heif_heic` 中的同名接口，两种格式均需启用 `encode`。

```rust
use heif_avif::{
    AlphaImage, EncodeError, EncodeMode, Format, GridEncoder, GridEncodeOptions,
    GridTransform::{Crop, Mirror, Rotate},
};

fn views(left: &AlphaImage, right: &AlphaImage) -> Result<(Vec<u8>, Vec<u8>), EncodeError> {
    let options = GridEncodeOptions {
        tile_size: (96, 96),
        color: EncodeMode::Lossless,
        ..Default::default()
    };
    let mut grid = GridEncoder::new_planar_with_alpha(
        180, 96, Format::I420p10, 12, false, options,
    )?;
    grid.add_planar_tile_with_alpha(1, 0, right)?;
    grid.add_planar_tile_with_alpha(0, 0, left)?;
    let original = grid.finish()?;
    let canvas = [Crop { left: 4, top: 2, width: 172, height: 90 }, Rotate(1)];
    let changed = grid.finish_with_transforms(&canvas, &[&[Mirror(1)], &[]])?;
    Ok((original, changed))
}
```

- 颜色和 Alpha 使用各自的 8、10 或 12 位深度。高位深样本存放在小端 16 位字的低位。采样、色彩描述和画布约束见[原生平面](grid-native.zh-CN.md)。
- 预乘标记描述输入颜色与 Alpha 的关系，不自动乘除颜色。第一个成功提交的图块确定色彩描述。后续图块的位深、预乘标记、格式与色彩描述须一致。两个平面都编码成功后才占用图块位置，失败可重试。默认 Alpha 无损，可单独设定质量。
- 最多 499 对透明图块。编码器仅保留压缩结果。调用 `finish` 或 `finish_with_transforms` 不消耗图块，变换参数出错也可以重试。

## 变换顺序

1. 先补齐每个输入图块。仅提供可见样本时，按平面重复最右列和最底行。子块变换作用于整个补边后的图块。镜像或旋转可能把补边移到可见侧，需要控制边缘内容时应提供完整图块。
2. 按存储行序提供子块操作列表，与提交先后无关。外层空列表表示全部不变。否则须为每块提供一组操作，允许个别组为空。变换后所有块须具有相同尺寸及采样，且仍能以原行列数覆盖画布。AVIF 子块须满足最小尺寸和采样对齐要求。
3. 按画布尺寸截去右侧和底部多余部分，再执行画布操作。普通透明网格为两层写入相同属性。两层图块裁剪后布局匹配时仍可随机访问。独立 Alpha 布局不匹配时按整图解码。
4. 每层的每种属性最多一次。整数 `Crop` 严格检查范围。需要分数窗口时用 `CleanAperture([u8; 32])`，按[原版取整顺序](grid-native.zh-CN.md#裁剪方向与插值)求交。`Rotate(1)` 为逆时针 90°，`Mirror(0)` 上下翻转，`Mirror(1)` 左右翻转。写出 MIAF 文件时应遵循裁剪、旋转、镜像顺序。接口保留调用方顺序，其他顺序仅验证了此处列出的读取器行为。

`GridTransform::from_exif_orientation(n)` 将 1 至 8 中的单个 Exif 方向值转为有序操作，非法值返回错误。`GridTransform::concat_orientation(first, second)` 按先后顺序合成两个方向值，越界时按原版返回 1。原版两个编码器各写出 8 个方向，属性与 Rust 结果一致。另对照了 `heif_orientation_concat` 的 64 个有效组合和 36 个取值含 0 或 9 的组合。

## ISO 21496-1 增益图

`heif_core::GridView` 指定画布尺寸、主图及子图块的操作。用 `mux_grid_with_transforms` 封装普通网格，或用 `mux_iso_gain_map_grid_with_transforms` 封装已有的 SDR、10 位 PQ 或 HLG 底图图块与单张增益图。变换后的尺寸决定 `tmap` 的 `ispe`、增益缩放比例和独立 Alpha 的尺寸。该 ISO 封装入口接收最终显示坐标下的增益图及可选整幅 Alpha，不会再对它们套用底图变换。

解码时分别计算底图、增益图及 Alpha 的显示坐标。主图裁剪、子图块变换或需要色度升采样的方向操作可能额外分配原生平面画布，再分条送入合成器。不需要这些操作的网格继续沿用原来的分块路径。

当前限单层网格。高层 `encode_iso_gain_map` 的 10 位像素输入仍限单块，分块 10 位底图可通过上述压缩包接口封装。变换后的标量增益网格限 8 位单色，三通道增益网格限 8 位。暂不支持任意嵌套网格、分块增益纹理写入、变换后的厂商专用 YUV 增益图或 libavif 专用 PQ 合成路径的子块变换。

## 对照结果

Linux x86-64 小端，原版 libheif v1.23.7。以下为功能验证，未测性能或内存。写入用例通过公开 Rust 接口生成完整文件，不改写测试文件的容器字节。

| 用例 | 结果 |
| --- | --- |
| [144 份增量编码](grid-writer.csv) | HEIC、AVIF 各 72 份。其中 72 份带 Alpha，48 份颜色和 Alpha 位深不同，36 份预乘。整图原生平面、完整图块、布局和关联标记均与原版相符。另核对 72 组不透明 RGB8 和其中 48 组高位深 RGB |
| 24 份原始视图，120 份变换视图 | 每组原始视图无损回读与源数据一致。每组变换视图的 `mdat` 与对应原始视图完全相同。用独立坐标公式另核对 136 组 Y 和 72 组 Alpha。8 组有限范围升采样会转换亮度，仅与原版输出比较 |
| 576 个可见图块区域 | 原位深 YUV 与 Alpha 全部一致。直接使用原版联合裁剪有 568 个一致，8 个区域出现下述 Alpha 位深变化 |
| [48 份完整 ISO 文件](grid-hdr.csv) | 每份 4 个底图块。覆盖 SDR、PQ、HLG，单通道 2 倍与三通道 16/7 倍缩放、奇偶裁剪起点、不透明与 12 位直通 Alpha。在 1 和 4 线程下共 96 组 RGB16 或 RGBA16 与原版解码后独立 C++ 合成的结果逐字节一致 |
| 底图和增益网格均有变换 | [内部合成测试](../crates/native/hdr/transformed.rs)分别解析两个网格，使用同一份 ISO 参数，与预先按显示坐标生成的像素对照。两种格式、三种底图、两种增益图和两种线程数共 24 组。此项不覆盖分块增益纹理封装 |

### 联合裁剪的 Alpha 精度

4 个 `rotate-clap` 文件在奇数列起裁时，原版 `heif_image_crop` 将 10 位 4:2:0 升为 4:4:4，同时把 12 位或 8 位的 Alpha 换算成 10 位。12 位丢弃最低两位，8 位通过位复制升位。8 个区域共 60,264 个 Alpha 样本符合这两种换算规则。Rust 原生接口保留原位深，逐字节匹配原版独立读取辅助图再裁剪的结果。CSV 将联合裁剪、独立裁剪和受影响样本数分别记录。

## 回归和复测

[251 份官方 AVIF](avif-official.csv)中 247 份主图像素一致，4 份双方拒绝。15 份增益图候选中 11 份增益和合成一致，4 份双方拒绝处理增益。11 份可读取的网格主图另做[原生平面对照](grid-native-official.csv)。本地 15 张 iPhone HEIC 实拍核对整图、702 个完整图块及对应可见区域，原生 YUV 和 RGB8 均一致。仅保留汇总，不提交原图、个人元数据或逐张输出。

按[基准构建说明](benchmarks.zh-CN.md)准备原版。以下命令在仓库根目录执行。`alpha/check.sh` 构建复用的两种原版解码与独立合成程序。

```sh
bash benchmarks/alpha/check.sh
bash benchmarks/grid/build.sh
python3 benchmarks/grid/writer.py --output target/alpha-oracle/grid-writer.csv
python3 benchmarks/grid/hdr.py --output target/alpha-oracle/grid-hdr.csv
cmp docs/grid-writer.csv target/alpha-oracle/grid-writer.csv
cmp docs/grid-hdr.csv target/alpha-oracle/grid-hdr.csv
```

完整网格、官方样本与本地实拍的复跑命令见[原生平面验证](grid-native.zh-CN.md#复跑)和[官方样本清单](../benchmarks/avif-gain/README.md)。
