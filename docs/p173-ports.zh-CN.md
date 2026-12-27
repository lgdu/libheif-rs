# P17.3　Catch2 分支与独立导入测试

[逐项证据](p17/ports-details.csv) · [导入摘要](p17/ports-io.csv) · [公开接口与工具复测](p17/ports.csv) · [兼容性矩阵](compatibility/test-details.csv)

按 libheif 1.23.7 的源码位置复核 210 行，包括 144 个 `SECTION`、3 个 `DYNAMIC_SECTION` 和 63 个 `GENERATE`。**208 行已验证，2 行仅验证部分取值。** 本次在 Linux x86-64 执行有新增断言记录的 89 行，复跑已有双端记录的 28 行，其余 93 行核对既有证据。父用例通过不能代替分支记录。

| 证据类别 | 行数 | 核对内容 |
|---|---:|---|
| `prior` | 93 | 保留原有独立移植与断言证据，未在本轮重跑，不填新取值 |
| `dual-port` | 28 | [P16.2 双端分支](p16/port-details.csv)的 43 组记录，复测结果相同 |
| `rust` | 87 | 新记录的 Rust 分支，按实际执行顺序保留生成器取值与重复次数 |
| `matrix-subset` | 2 | 正向与反向颜色状态组合仅覆盖部分取值，保留局部验证 |

[审计脚本](../benchmarks/c-api/p173/details.py)从经 SHA-256 校验的上游归档解析各分支及其所属用例。对此前缺少分支记录的 73 个固定分支和 16 个生成器，按全名执行 6 个 `heif-core` 测试和 16 个 `heif-capi` 测试。运行器要求命中所有指定测试、无忽略或失败，并从成功测试的输出收集断言后的记录。新记录分布在 8 套程序中。

| 上游程序 | 行数 | 检查重点 |
|---|---:|---|
| `add_channel_checks`、`fill_channel`、`plane_layout` | 30 | 奇数尺寸、交错字序、通道位宽、缺失与额外平面、转换前校验 |
| `pixelimage_overlay` | 11 | 颜色和透明平面尺寸、不同位深、拒绝不兼容样本后画布不变 |
| `av1_coded_size` | 3 | UVLC 的 21 和 31 个前导零、两组无显式长度的 OBU 头 |
| `image_description_metadata` | 3 | 三种样本描述、两种 RGB 选择、两种自动纠正设置的全部 12 组逐帧检查 |
| `conversion_operator_contract` | 8 | 额外或缺失平面、错误尺寸和位深、声明单色却带色度平面 |
| `conversion` | 34 | 采样偏好、矩阵、独立 Alpha、SharpYUV、背景合成、混合精度与 SDR 选路 |

## 颜色转换边界

* [不支持的矩阵](https://github.com/strukturag/libheif/blob/v1.23.7/tests/conversion.cc#L576)按上游条件排除默认矩阵、相同矩阵且范围相同的组合。剩下的输入、输出状态各 48 种，包含 4:2:0、4:2:2、4:4:4、8/12 位、有无 Alpha、矩阵 11 和 14、全范围与限幅。每种偏好都应拒绝 1,728 个状态对，七种偏好共 12,096 对。分别检查指定目标位深的 YUV 转换和携带对应蒙版的渲染。此项仅验证拒绝行为。
* [受支持的矩阵](https://github.com/strukturag/libheif/blob/v1.23.7/tests/conversion.cc#L526)在五种偏好下各完成 182 次往返，另两种严格指定 SharpYUV 的偏好各完成 38 次，合计 986 次。其余要求解码器下采样到严格 SharpYUV 的路线预期拒绝。测试检查 Alpha、无损路径和 38 dB 误差门槛。上游第 526、528 行还会组合单色、交错 RGB、不同目标位深和增删 Alpha 等状态。现有 Rust 解码入口不能独立指定所有这些目标，保留两行局部验证。`values` 中这四个颜色状态生成器记录的是每种偏好的状态对数，不能把来源与目标重复相加。
* [第 1186 行](https://github.com/strukturag/libheif/blob/v1.23.7/tests/conversion.cc#L1186)调用实际 SharpYUV 编码准备路径。对 64 × 64 的 10 位 RGB 和 8 位 Alpha，确认 4:2:0 输出和全部 4,096 个 Alpha 样本由 200 扩到 803。另验证完全透明的单色图覆在红色背景上时使用 BT.601 亮度。
* [第 1838 行](https://github.com/strukturag/libheif/blob/v1.23.7/tests/conversion.cc#L1838)联查核心像素与 C 解码适配层的选路。混合位深降至 8 位，统一 8 位保持原值。额外使用降位器明确拒绝的有符号分量验证旁路，统一 8 位可读，混合 8/16 位拒绝。此处验证 Rust 等价行为，上游私有 C++ 转换图没有直接暴露。该行的 `test` 用竖线分隔两个独立测试名。

## 独立导入与上游对照

[公开接口运行器](../benchmarks/c-api/p162/ports.py)默认使用[测试专用 Rust 读取器](../benchmarks/c-api/p162/import.rs)，仅处理归档中校验过的 6 份 PNG 和 6 份 TIFF，以及本地合成的 7 组 Exif 目录。默认构建使用 zlib 展开 PNG 数据，免去链接上游 heifio、libpng 和 libtiff。C++ 仍负责其余用例所需的样本构造和包装器调用。指定 `--heifio` 后重新编译为原版导入对照客户端。

两种客户端分别加载原版与 Rust 动态库，各通过 142 个用例及 8 次不同编码器的混合尺寸复测。12 个图像用例通过 C 接口建立或查询图像，按行提取有效样本并排除对齐填充。7 个 Exif 用例只检查独立辅助函数，记录方向查询与编辑后的完整数据。19 组结果逐字节比较两端，再复核独立导入与原版导入的长度和 SHA-256。此处不增加生产库的文件格式支持声明。

活跃用例计数保持 546 项。上游 `encode.cc` 中两条 `#if 0` 仍列为停用。协议验证与构建环境分开统计，未将其他架构、插件配置或工具链视为本轮已测。

## 复跑

使用 Linux x86-64、Python 3.10 以上、已安装的项目原生依赖和已缓存的 Cargo 锁定依赖。将 `HEIF_RS_SHARPYUV_DIR` 设为含 `libsharpyuv.so` 的目录。未启用 SharpYUV 时分支审计会明确失败。库外的独立客户端使用 Rust 1.85.0、bindgen CLI 0.71.1、libclang、C++20、zlib、FFmpeg 和 FFprobe。上游动态库、插件及可选对照归档按 [P16.2 复跑说明](p162-ports.zh-CN.md#复跑)准备。每次为公开接口运行器选择新的工作目录。

```bash
export CARGO_BUILD_JOBS=1
export LD_LIBRARY_PATH="$HEIF_RS_SHARPYUV_DIR:${LD_LIBRARY_PATH:-}"
python3 -B benchmarks/c-api/p173/details.py --work target/p173-details --check

args=(--source "$UPSTREAM_SOURCE" --prefix "$UPSTREAM_PREFIX"
      --original "$UPSTREAM_SO" --rust "$RUST_SO" --modules "$PLUGIN_DIR" --check)
python3 -B benchmarks/c-api/p162/ports.py "${args[@]}" --work target/p173-rust
python3 -B benchmarks/c-api/p162/ports.py "${args[@]}" --work target/p173-oracle \
  --heifio "$HEIFIO_ARCHIVE"
cmp target/p173-{rust,oracle}/ports-io.csv
python3 -B -m unittest discover -s tools/compatibility
```
