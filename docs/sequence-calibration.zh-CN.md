# P10.24　动态深度标定和相机坐标

[动态标定逐文件结果](sequence-calibration.csv) · [变换与外参逐文件结果](camera-projection.csv) · [多图与深度回归](sequence-depth.csv) · [兼容性矩阵](compatibility.zh-CN.md)

**按显示时间选标定，按深度图自己的几何关系反投影。** 完整的深度换算还需要源文件的量化约定。视差图需要已校正的立体参数，输出距离与基线使用同一长度单位。

## 读取随时间变化的标定

```rust
use heif_core::{HeicTrack, SequenceMovie};

fn inspect(bytes: &[u8], pass: u64, frame: usize) -> Result<(), heif_core::ItemError> {
    let movie = SequenceMovie::parse(bytes)?;
    let main = HeicTrack::parse(bytes)?;
    let Some(depth) = main.depth_track() else { return Ok(()) };
    let Some(timeline) = movie.depth_calibration_timeline(depth.id)? else { return Ok(()) };
    if let Some(snapshot) = timeline.at_frame(depth, pass, frame)? {
        let rep = &snapshot.calibration.representation;
        println!("{:?}  {:?}", rep.kind, snapshot.extrinsics);
    }
    Ok(())
}
```

AVIF 使用 `AvifTrack`。`pass` 和 `frame` 从 0 开始，帧号只计算可见帧。`at_frame` 使用该帧在整部动画中的起始显示时间，包括前面各轮和空白段。直接查询 `at_timestamp(pts, timescale)` 时传入从动画起点累计的时间。查询采用整数交叉相乘和二分查找，在切换点立即使用新值，结束时返回 `None`。空白段可以查询标定，不产生图像。若在一帧中间改变标定，按时刻查询可得到新值，按帧查询保持帧开始时的值。

- [v1 与 v2 传递约定](sequence-depth.zh-CN.md#calibration-v2)使用 HEIF 的 `meta/urim` 轨和 `cdsc` 引用。载荷语义是 libheif-rs 项目扩展。静态读取接口 `depth_calibration` 保持原有 v1 行为，遇到 v2 会提示使用时间轴，避免悄悄只取首条。
- 写入时用 `SequenceMuxer::add_depth_calibration_track(depth_id, timescale, &updates)`。每个 `DepthCalibrationSample` 含正时长、完整的 `DepthCalibration` 和可选外参。当前只支持有限时长、全轨覆盖、无独立编辑列表的标定轨。快照不插值，不从上一条继承缺省字段。先按被关联轨的剪辑和循环排好全部更新。
- `export_for_player` 同步截取标定前缀。若截断点不在原时基上，采用能精确表示它的时基，裁短最后一个样本。测试中 100 Hz 标定轨在 45 ms 截止，导出改用 200 Hz，前两个样本为 4 和 5 个刻度。标定字节计入 `max_media_bytes`。不能精确表示或超限时返回错误。

## 将显示像素还原到相机坐标

```rust
use heif_core::{ImageIndex, ItemError};

fn world_point(bytes: &[u8], id: u32, xy: (f64, f64), z_metres: f64)
    -> Result<Option<[f64; 3]>, ItemError>
{
    let index = ImageIndex::parse(bytes)?;
    let Some(model) = index.camera_projection(id)? else { return Ok(None) };
    let Some(pose) = index.camera_extrinsics(id)? else { return Ok(None) };
    let point = model.unproject(xy, z_metres)?;
    Ok(Some(pose.camera_to_world(point, 1e-6)?))
}
```

传深度项的 ID。`ImageIndex::depth_image_id(master)` 返回它与父图的绑定。内外参只取当前项，不能把两台相机或不同尺寸的主图和深度图默认当成同一光学系统。动画可用 `CameraIntrinsics::projection((width, height), &ops)`，尺寸取该帧的原生描述，操作顺序与实际显示一致。

1. 像素中心从 `(0,0)` 起算。按原始 `ispe` 还原内参 K，按关联顺序应用 `clap`、`irot` 和 `imir`，得到二维仿射矩阵 A。显示投影为 `A × K`。90° 和 270° 会交换宽高，镜像改变符号，裁剪改变原点。主点允许在可见区外。
2. `to_original` 逆变换显示坐标。给定原始像素 `(u,v)`，先算 `y = (v − cy)/fy`，再算 `x = (u − cx − skew × y)/fx`。`unproject` 返回 `Z × (x,y,1)`。`range` 给出该向量的模。
3. `cmex` v0 支持有符号位置、16 或 32 位定点四元数和世界坐标系编号。`w = sqrt(1 − x² − y² − z²)`。坐标换算采用 `P = R p + C`，逆向采用 `p = Rᵀ (P − C)`。存储位置单位为微米，调用方传入换算系数。省略的旋转按单位矩阵、省略的坐标按零参与计算，原始存在标记保留。跨相机计算前应确认世界坐标系和单位一致。
4. 静图可用 `mux_calibrated_image` 写入相机参数和有序变换。集合可用 `set_camera_intrinsics` 和 `set_camera_extrinsics` 按项替换或清除。当前未处理镜头畸变、跨相机自动配准和其他版本的 `cmex`。

## 非均匀视差

依据 [ITU-T H.265 (09/2023)](https://www.itu.int/rec/T-REC-H.265-202309-I/en) 表 G.3 和式 G-10。模型保存的是偏移量。设最大码值为 M，内部偏移量有 n 个，两端补零。第 i 个节点的基准位置是 `floor(M × i / (n+1))`，横坐标减偏移，纵坐标加偏移。`linear_disparity_code` 在相邻节点间插值，四舍五入并裁到全范围。只计算所需条目，不为每个点分配整张查找表。

`distance` 用还原后的码值映射到 `d_min … d_max`，再算 `Z = fx × baseline / (d − d∞)`。仅对 1 至 63 个内部节点、16 位以内的偏移量和严格递增的横坐标提供换算。原有 SEI 字节读写可保留更大的模型，遇到不适合换算的曲线会拒绝给出距离。缺端点、缺立体参数和非正分母均报错。

**均匀 Z 的方向需要显式选择。** 对于类型 2，原有 `distance` 和 `PlanarImage::depth_distance_at` 保留零码对应近端的约定。按表 G.3 解读零码对应远端的文件时，使用 `distance_h265(code, bits, stereo)`。其余三种表示在两个入口中的方向相同。

## 原版对照与独立验证

Linux x86-64，原版 libheif 1.23.7。动态标定和已知相机位姿来自合成输入。原版静图写入使用公开的原始属性接口，属性由 Python 独立打包。

| 专项 | 覆盖 | 结果 |
|---|---|---|
| 动态深度 | HEIC、AVIF 各 12 份，8/10/12 位，四种起始表示 | 原版逐包核对 144 个更新的 URI、引用、时长、载荷及相应深度帧。Rust 另验跳转、重封装和 768 个距离点 |
| 相机几何 | 144 份静图，双方各写 72 份，36 种变换顺序 | 原版旋转矩阵和解码亮度逐项匹配。Python 直接重排像素地址，另用四元数向量运算验证 390,144 个三维点，最大绝对误差 8.88 × 10⁻¹⁶ 个测试单位 |
| 多图与固定标定 | 原有 144 份双向互读 | 四类深度表示共 2,880 个距离点通过独立公式复算，含 720 个新增非均匀视差点 |
| 非均匀视差查表 | 模型 `[1,3,7]`，8/10/12/16 位 | 全部 70,912 个码值与独立浮点整表实现一致 |
| 公开深度样本 | [HEIC 静图和 AVIF 动画](sequence-depth-public.csv) | 1,192,500 个原生深度值与原版一致。两者均无距离标定，不能验证真实物距 |

**原版接口的两个边界**

- [原版相机属性处理](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/context.cc#L785-L864)返回焦距、主点、斜切五个量。将它们直接排成上三角矩阵，只有 12/144 份与显示投影相同，均为无变换或仅镜像。其余 132 份带裁剪或旋转。原版解码图像与 Rust 在这些文件中仍逐像素一致。这里单列矩阵表达差异，不将其计作像素解码失败。
- 原版不解释项目的动态标定语义，[原版 SEI 读取](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/codecs/hevc_boxes.cc#L519-L569)也没有返回非线性曲线。动态距离和世界坐标的正确性由独立公式校验。稳定 API 直接提供外参旋转矩阵，位置和世界坐标系编号另用同一版本的实验接口核对。

## 复跑

```sh
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
cargo test --locked -p heif-core --test depth --test sequence_writer --test pair
python3 benchmarks/sequence/calibration.py --check
python3 benchmarks/sequence/album.py --check --heic-data target/heic-public/data --avif-data target/avif-iso/official
# Linux 上附加核对未从共享库导出的实验接口。需要 CMake Unix Makefiles。
bash benchmarks/sequence/check-camera-experimental.sh
```

公开语料的获取和完整回归见 [HEIC](heic-public.zh-CN.md) 与 [AVIF](avif-sequence.zh-CN.md)。新测试仅保存数值结果，不将媒体写入仓库。
