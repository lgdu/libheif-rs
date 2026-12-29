# P19.1　颜色转换精度与 SharpYUV

[P18 基线](p18/color.csv) · [新探针](../benchmarks/c-api/p181_color.py) · [Rust 测试](../crates/heif-pixels/tests/color_state.rs) · [双平台任务](https://github.com/lgdu/libheif-rs/actions/runs/52516913047)

## 给调用者的建议

常规转换使用 [`ColorState::convert`](../crates/heif-pixels/src/convert.rs)。单独补不透明 Alpha 时，它会保留输入 Y、Cb、Cr 的原始码值。需要与 libheif 1.23.7 对照时可用 `ColorState::convert_libheif`，参数相同。原版有时会先通过 RGB 再转换回 YCbCr，可能产生裁切或重采样。两种入口都把新 Alpha 填为目标位深最大值。已有 Alpha 单独换算位深，颜色转换不处理预乘关系。

这项策略与解码时选择的 `AlphaPrecision` 相互独立。后者控制已有的异位深 Alpha 怎样写入 RGBA。这里一个颜色状态的所有分量共用相同位深。

## 常值与非均匀输入

取 libheif 1.23.7 的 `tests/conversion.cc` 两个生成器组成 74×74 个输入输出状态，每对应用 7 种偏好。每种构建、每种图样分别检查 38,332 对。严格筛选下原版不支持的路径单独计数。两项总数不可相加当作不同功能。

| 每种图样 | 原版成功 | 常值一致 | 兼容模式渐变一致 | 兼容模式细线一致 | Rust 另支持 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [关闭 SharpYUV](p19/color.csv) | 25,976 | 25,976 | 25,976 | 25,976 | 156 |
| [启用 SharpYUV](p19/color-sharp.csv) | 27,488 | 27,488 | 27,488 | 27,488 | 132 |

与仓库的[原生对照套件](../benchmarks/c-api/native.sh)一致，主对照用 `-ffp-contract=off` 编译原版，浮点乘法与加法分别舍入。原版关闭 SharpYUV 的常值测试通过 421,376 条断言，打开后通过 448,652 条。保留原版的回转 PSNR 和通道形状检查。

P18 的 5,137 组差异中，5,079 组涉及位深变化。以 12 位颜色转成 8 位为例，先削减输入精度会改变矩阵的乘积，先转颜色则会在另一端舍入。Rust 现在根据[原版操作顺序与代价](../crates/heif-pixels/src/convert/route.rs)选择转换步骤，保留等代价时的选择顺序，并区分交错 RGB8 和平面 RGB 的定点运算与色度平均。中间布局变化复用 G、B、R 平面。原版没有路径的补 Alpha 扩展另与无 Alpha 的输出核对。

[渐变和细线，关闭](p19/patterns.csv)及[开启](p19/patterns-sharp.csv)使用同样的 12×8 可见区域。两个实现各自填充按通道错位的全范围渐变和单像素横竖线。保留形状检查，逐个比较输出通道的可见样本。非均匀输入只比较正向结果，不套用常值图的回转 PSNR 阈值。两个开关、两种非均匀输入每个平台共核对 29,740,032 个分量值。

- `exact` 记录兼容模式与原版完全一致的状态对。分组区分布局、位深、单色、采样、矩阵和范围、矩阵伴随采样及 RGB 与 YUV 互转。
- `preserved` 记录默认模式保留原 YUV 而与兼容模式有差异的状态对。关闭时每种非均匀输入有 124 对，开启时 136 对，全部只增加不透明 Alpha。默认值另对照输入平面，Alpha 对照兼容输出。
- 74 种状态包括 8、12 位。另有 10 位、单像素轴、奇数尺寸和大小端专项。未把这些专项外推为完整的十位状态组合。

## ARM64 编译器默认舍入

额外保留 ARM64 上原版默认优化的[关闭结果](p19/patterns-native-arm.csv)与[开启结果](p19/patterns-native-arm-sharp.csv)。对相同代码和样本仅改变原版浮点收缩选项。默认优化下只有 12 位渐变出现差异，最大为 1 个码值。两项测试均在关闭浮点收缩后归零，符合乘加合并改变中间舍入的特征。常值、8 位、细线及 Alpha 均不受影响。主对照仍要求逐个样本一致。

| SharpYUV | 不同的状态对 | 仅矩阵或范围 | 矩阵与采样 | RGB 与 YUV 互转 | 不同的分量值 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 关闭 | 216 | 4 | 8 | 204 | 624 |
| 启用 | 214 | 4 | 8 | 202 | 618 |

两个构建的可达路径不同，表中的 624 和 618 是可见分量值计数。它们与仅补 Alpha 的默认保色差异分开计算。

## 复现

先对原版配置 `-DBUILD_TESTING=ON -DWITH_REDUCED_VISIBILITY=OFF -DCMAKE_CXX_FLAGS=-ffp-contract=off`，分别设 `-DWITH_LIBSHARPYUV=OFF` 和 `ON` 并构建 `conversion`。以下在仓库根目录执行。原版的测试文件只在临时目录插入记录代码，原始文件由 SHA-256 校验。

```sh
env -u HEIF_RS_SHARPYUV_DIR python3 benchmarks/c-api/p181_color.py \
  --source "$src" --build "$off" --work target/color-off --check
env -u HEIF_RS_SHARPYUV_DIR \
  python3 benchmarks/c-api/p181_color.py --sharp \
  --source "$src" --build "$on" --work target/color-on --check
```

P19 使用原生 C SharpYUV。从 P20 起，main 默认启用 [sharpyuv-rs](https://github.com/lgdu/sharpyuv-rs)，Rust 侧无需安装 C SharpYUV。通过 `HEIF_RS_SHARPYUV_DIR` 可显式指定系统 C 库路径，`HEIF_RS_DISABLED=sharpyuv` 可关闭此功能。静图颜色转换、序列平面转换和 C 编码共用[同一个边界检查及转换实现](../crates/heif-pixels/src/convert/sharp.rs)。SharpYUV 只输出 4:2:0，不接受 GBR 矩阵作为目标。实际需要下采样时，严格选择会拒绝不可用的路径。ARM64 默认优化诊断另使用不带 `-ffp-contract=off` 的原版构建，并传入 `--native-arm`。
