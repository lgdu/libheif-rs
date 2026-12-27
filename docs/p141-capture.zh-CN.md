# P14.1 采集参数与显示坐标

[上一批的迁移规则](p141b.zh-CN.md)保留原始栅格。现在还可以将 `unci` 的裁剪和方向应用到像素，再选择是否迁移标定。公开 C ABI 不变。

## 选择坐标系

- 需要原始传感器坐标时，C 客户端设置 `ignore_transformations = 1`。Rust 使用 `PrimaryItem::coded_view().decode_uncompressed()`。
- 需要显示图像时，使用默认 C 解码或 Rust 的 `uncompressed::Image::decode`。按属性关联顺序处理 `clap`、`irot`、`imir`，先计算裁剪与当前画面的交集，再按像素中心回查源坐标。独立读取存储图块按方向选择图块，父图裁剪仅影响图块网格偏移。
- 需要把显示图转存并保留采集参数时，在目标编码器上显式启用 `libheif-rs:preserve-capture`。Rust 通过 `ImageIndex::raster_transform` 得到同一映射，使用 `CameraCalibration::transformed` 转换相机属性。解码像素与是否允许迁移标定分别判断。
- 已知相机五参数不能完整描述一般的 90° 投影。如需完整矩阵，使用 `ImageIndex::camera_projection`。不能无损写回时，显式迁移报错且不发布图像句柄。

## 数据保留规则

| 输入 | 处理及边界 |
|---|---|
| 内参和外参 | 用整数计算新投影和归一化系数。检查定点数分母、共用小数位数和有符号范围。保留相机外参和原生或 UUID 表示。编码器在右侧或下方补边时，按实际存储尺寸重新归一化。 |
| 坏点表 | 按行、列顺序变换每个坐标，去除裁剪区外的点、行和列。旋转交换轴时，整行和整列也互换。输入超出原栅格时，拒绝显式迁移。 |
| 非均匀性校正与偏振 | 完整像素网格的增益、偏移跟随像素。偏振周期表支持平移换相。低分辨率校正表的原点或偏振角的方向约定不明确时，拒绝显式迁移。没有把校正值应用到像素上。 |
| Bayer 和自定义分量 | 保留滤色阵列位置、增益位模式、分量类型及私有 URI。奇数图块起点会改变 Bayer 相位，写入时检查局部相位。压缩验证指 `unci` 的通用压缩。将 Bayer 或私有分量无损塞进 HEVC、AV1 可视通道不在范围内。 |
| 色度子采样 | 对齐时保留原样本。若裁剪切开色度单元或旋转交换非对称采样轴，展开到 4:4:4，每个源单元覆盖对应像素。需要此展开时请选择原生自动输出或 4:4:4。 |
| 资源限制 | 带预算的 Rust 解码分别校验原始包与原始平面之和、原始平面与显示平面之和。输出逐平面替换。相机参数不适用于任意缩放。 |

## 可复现验证

本地 Linux x86-64 使用同一 C 客户端切换原版 libheif 1.23.7 与 Rust 动态库，新增坐标检查全部通过。原 [108 条相机记录](p141b/camera.csv)与 [62 条传感器记录](p141b/sensor.csv)逐字段一致。另以 Rust 文件入口读取原版两张带变换的 `unci`，64×32 和 32×64 结果均等于从原始栅格手动应用映射的结果。49,152 字节的预算允许解码，少 1 字节返回 `ItemError::Limit`。

[核心测试](../crates/heif-core/tests/capture_display.rs)包含 6 项，覆盖 8 种旋转镜像组合、子采样、UUID 精确换算、单像素裁剪、奇数起点 Bayer 和增量写入。12 位 Bayer 与 24 位私有分量各测无压缩、Zlib、Deflate、Brotli。每种组合乱序写入 4 个图块，再覆盖 1 个，共 40 次快照。每次比较全图、单块和越界写入失败后的字节。

[原版 C 客户端](../benchmarks/c-api/p141b_camera.c)由[对照脚本](../benchmarks/c-api/p141b_camera.py)编译一次，切换两套动态库。新增断言不计入旧相机 CSV 的记录数。分别由两库生成两种带坏点和相机属性的 `unci`。两库逐像素验证 64×32 裁剪镜像及 32×64 裁剪旋转镜像。Rust 另检查坏点位置、整行与整列、可表示矩阵的跨格式转存及不可表示矩阵的拒绝行为。

HEIC 特例中，x265 将 64×32 补为 64×64。两库的兼容查询接口遵循 libheif 1.23.7 的名义裁剪原点，读得主点 `(31, 32)`。按实际裁剪重解后转存回 `unci`，物理主点应为 `(31, 16)`，焦距应为 `(-128, 128)`。对照脚本分别核对两种结果。该测试使用合成数据，公开 HEIC 和 AVIF 文件不提供上述传感器表覆盖保证。

```sh
cargo test --locked -p heif-core --features compression --test capture_display
cargo test --locked -p heif-capi --lib capture_tests
cargo build --locked -p heif-capi
python3 benchmarks/c-api/p141b_camera.py --prefix "$LIBHEIF_PREFIX" \
  --original "$LIBHEIF_EXTRA" --rust target/debug/libheif.so --output /tmp/camera.csv
python3 benchmarks/c-api/p141b_sensor.py --prefix "$LIBHEIF_PREFIX" \
  --original "$LIBHEIF_EXTRA" --rust target/debug/libheif.so --output /tmp/sensor.csv
```

`LIBHEIF_PREFIX` 指向原版头文件及链接库的安装前缀。`LIBHEIF_EXTRA` 指向启用了非压缩图像、x265、libaom、libde265 和 dav1d 的原版 libheif 1.23.7 动态库。
