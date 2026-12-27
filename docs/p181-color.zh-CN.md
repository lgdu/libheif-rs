# P18.1　独立颜色转换与上游状态组合

[七组结果和摘要](p18/color.csv) · [Rust 接口](../crates/heif-pixels/src/convert.rs) · [移植测试](../crates/heif-pixels/tests/color_state.rs) · [双端对照脚本](../benchmarks/c-api/p181_color.py)

在 Linux x86-64 上对照未启用 libsharpyuv 的 libheif 1.23.7。上游 [第 526、528 行](https://github.com/strukturag/libheif/blob/v1.23.7/tests/conversion.cc#L526)分别生成来源和目标，两行共享同一个 74 × 74 × 7 的组合空间，合计 **38,332 对**。原版可转换的 25,976 对 Rust 全部支持。原版 Catch2 的 421,376 条断言通过，Rust 独立验证了输出布局和 20,972 次可逆路径的往返质量。这两行在 [P17.3 存档](p173-ports.zh-CN.md)仍记录为局部验证，当前[分支矩阵](compatibility/test-details.csv)按本次完整遍历更新。

## 输入与输出

`heif_pixels::ColorState::convert` 通过来源和目标两个描述符独立指定布局、位深、Alpha、矩阵及范围。输入和返回值是无填充的连续字节，`byte_len` 给出每个布局所需的精确长度。该接口没有新增 C 导出符号。

- 单色、平面 YCbCr 4:2:0、4:2:2、4:4:4 和平面 RGB 使用 8 位字节或小端字的低 10/12 位。交错 RGB(A) 支持 8 位和大小端 10/12 位。奇数宽高的色度尺寸向上取整。
- 颜色和 Alpha 在每个描述符内共用位深。平面 Alpha 位于最后一面，交错 Alpha 位于每个像素末尾。新增 Alpha 全不透明，删除时不合成背景，输入应为非预乘样本。降深截掉低位，升深用高位重复填充。
- 矩阵和范围仅作用于 YCbCr。矩阵 2 按 6 处理，矩阵 0 表示 G、B、R 平面。这里不改变原色或传递函数，也不执行 ICC 变换。滤波沿用 `SequenceColorOptions` 第 1 版。严格模式按实际需要的滤波器判断能否转换，只改位深或 Alpha 不会触发重采样。
- [C 解码输出](../crates/heif-capi/src/decode/output.rs)另外修复了未指定 NCLX 时的异位深 Alpha。原色和矩阵归一后若没有转换，12 位 YUV 的 10 位蒙版仍保持 10 位，传递函数单独改变也不重采样 Alpha。实际改变范围时蒙版随输出位深转换。测试同时检查原始标签、位深和像素。[P18.2 的原版逐块写入对照](p18/grid.csv)中，6 份异位深 Grid 的 Alpha 位深及可见像素均相同。

## 原版对照

每组有 5,476 对。60 个 YCbCr 状态来自三种采样、两档位深、有无 Alpha 和五种信号。五种信号为默认值、GBR 全范围及限幅、SMPTE 240M 全范围及限幅。另有 10 个 RGB 和 4 个单色状态。上游集合使用 8、12 位，10 位、奇数尺寸、非均匀色度、非法长度、超出位深及非预乘透明像素由独立 Rust 测试补充。

| 严格选择 | 下采样 | 上采样 | 原版成功 | Rust 成功 | 双方输出全同 | Rust 往返 |
|---|---|---|---:|---:|---:|---:|
| 否 | 最近邻 | 最近邻 | 5,192 | 5,196 | 4,106 | 4,916 |
| 是 | 最近邻 | 最近邻 | 5,192 | 5,196 | 4,106 | 4,916 |
| 是 | 最近邻 | 双线性 | 4,120 | 4,140 | 3,277 | 2,996 |
| 是 | 平均 | 最近邻 | 4,056 | 4,076 | 3,266 | 2,996 |
| 是 | 平均 | 双线性 | 3,192 | 3,212 | 2,623 | 2,996 |
| 是 | SharpYUV | 最近邻 | 2,352 | 2,396 | 1,932 | 1,076 |
| 是 | SharpYUV | 双线性 | 1,872 | 1,916 | 1,529 | 1,076 |
| **合计** | | | **25,976** | **26,132** | **20,839** | **20,972** |

原版用 12 × 8 的分量常值图。两个程序都逐像素检查每个分量恒定，再以声明的通道顺序保留各分量数值。双方都成功时逐分量对照，**20,839 对输出相同，5,137 对颜色有舍入或路径差异**。8 位和 12 位的单分量最大绝对差分别为 2 和 21，Alpha 差为零。往返按上游方式逐平面计算 PSNR，同色彩空间、位深及矩阵范围且不改变采样的路径要求无损，其余可逆路径至少 38 dB。交错平面按像素数作分母，删除后恢复的 Alpha 以最大码值为参照。上述差值只描述此夹具，不能作为任意照片的误差上界。

Rust 额外成功的 156 对只涉及增加不透明 Alpha，其中单色 28 对、采样保持不变的 4:2:0 和 4:2:2 合计 128 对。逐项和原版相同目标去掉 Alpha 后的颜色比较，均相同，新增 Alpha 全部为最大值。双方都拒绝的 12,200 对中，1,960 对是彩色转单色，3,168 对是严格双线性扩展采样后的 GBR，7,072 对是严格指定的下采样不可用。原版构造管线只返回布尔值，拒绝分类由 Rust 错误和独立条件复核，上采样和下采样同时不支持时计入前者。此构建不含 SharpYUV，严格选择且确实需要下采样时返回错误。

## 复现

使用 libheif 1.23.7 源码和 Unix Makefiles 构建目录，开启测试和完整符号可见性。可复用 [P14 的构建](p142.zh-CN.md)。脚本在工作目录生成带观察点的临时副本，保留原版 Catch2 生成器、往返与断言，检查实际加载的库路径。Rust 侧只依赖公开像素接口。两个事件表各 38,332 行，按选项及双方状态匹配，检查重复、缺失、额外可达路径、拒绝原因和各通道差值。逐组摘要包含两端成功与拒绝记录。工作目录中保留 `original.csv`、`rust.csv` 和 `color.csv`。

```bash
cmake -S "$UPSTREAM_SOURCE" -B "$BUILD" -G 'Unix Makefiles' \
  -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=ON \
  -DWITH_REDUCED_VISIBILITY=OFF -DWITH_LIBSHARPYUV=OFF
cmake --build "$BUILD" --target conversion
python3 -B benchmarks/c-api/p181_color.py --source "$UPSTREAM_SOURCE" \
  --build "$BUILD" --work target/p181-color --check

cargo test --locked -p heif-pixels --test color_state
cargo test --locked -p heif-capi --features header-compression --lib decode::output
```
