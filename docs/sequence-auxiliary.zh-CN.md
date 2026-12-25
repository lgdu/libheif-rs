# P10.11　HEIC 和 AVIF 动画封面、预乘 Alpha 与深度轨

**Rust 和 libheif 1.23.7 直接互读了 160 份文件。** 逐文件比较，两端返回的封面、1,440 帧像素和时长一致。原版有两处需要调用者注意的行为。它的解码帧未报告轨道上的预乘标记，公开 API 也无法直接创建深度辅助轨。

[逐文件 CSV](sequence-auxiliary.csv) · [复跑程序](../benchmarks/sequence/auxiliary.py) · [兼容性矩阵](compatibility.zh-CN.md)

## 两端解码是否一致

| 写入方式 | HEIC / AVIF | 动画帧 | 两端封面与帧对照 | 其中含深度 | 与编码前输入完全一致 |
|---|---:|---:|---:|---:|---:|
| Rust 直接写入 | 55 / 55 | 990 | 110 / 110 | 74 | 110 / 110 |
| libheif 直接写入 | 25 / 25 | 450 | 50 / 50 | 0 | 42 / 50 |
| **直接互读合计** | **80 / 80** | **1,440** | **160 / 160** | **74** | **152 / 160** |
| libheif 编码后改标，独立对照 | 3 / 3 | 54 | 6 / 6 | 6 | 5 / 6 |

每份 64×64 动画包含 9 帧，时基 1,000，时长合计 334 毫秒。关键帧间隔 4，采用低延迟无损配置。主轨为 4:2:0，Alpha 与深度为单色。逐帧核对原生样本和时长，按 1、4 个解码线程各读一轮。Rust 另按帧号及每帧最后一个刻度逆序定位，直接组 5,760 次，改标组 216 次。文件数和帧数不重复计入线程和跳转。

[原版读取端](../benchmarks/sequence/auxiliary.inc)通过 `heif_context_get_primary_image_handle` 读取封面，按轨道 ID 查询辅助类型和引用。颜色与 Alpha 随主轨交付，深度用独立轨道逐帧读取。每轮读到序列结束，核对深度帧数、时长及位深。两端读到的颜色和辅助样本都与另一个读取端逐字节比较。CSV 的 `changed_source_bytes` 另记录读回动画与**编码前**输入的差异，两个判据独立。

## 封面

| 直接写入的封面 | Rust | libheif |
|---|---:|---:|
| 单图配独立 Alpha，非预乘 / 预乘 | 18 / 18 | 12 / 12 |
| 不透明双图块 Grid | 18 | 12 |
| 透明双图块 Grid，非预乘 / 预乘 | 18 / 18 | 12 / 0 |
| `iden` 恒等派生图 | 18 | 0 |
| `iovl` 叠加图 | 2 | 2 |

封面为 128×64。单图、Grid 与 `iden` 覆盖 8、10、12 位，逐平面与源数据核对。原版透明 Grid 将 Alpha 挂到各个图块，Rust 输出独立的透明度网格，两种布局均可读。`iovl` 使用 8 位灰阶内容，向右平移 16 像素并裁去右边缘，按预期的黑色背景和 RGB8 像素核对。表中 0 表示此写入方向未测该组合。

两种 `SequenceEncoder` 均可在第一帧前调用 `set_cover_with_alpha`，或将静图编码器生成的完整文件交给 `set_encoded_cover`。[SequenceCover](../crates/heif-core/src/pair.rs)解析图像关系，保留压缩数据、图像属性和引用，按新文件头长度调整 `iloc` 位置。限制为本库同编码格式、一个可见主图、单一本地 `mdat` 的静图布局。不接受任意第三方文件重封装。封面不占动画帧数，尺寸、位深及预乘标记均独立。

## 预乘和深度

- 调用 `set_premultiplied(true)` 表示颜色已由调用者预乘，必须每帧提供 Alpha。写入端不改样本。`pict` 通过 `prem` 指向 Alpha，Alpha 及深度分别通过 `auxl` 指回主轨。Rust 核对关联关系，拒绝悬空、指向深度或自引用的 `prem`。`track().is_premultiplied()` 与 `SequenceFrame.premultiplied` 均保留声明。
- 100 份预乘动画中，Rust 写 74 份，原版写 26 份。原版写入时设置图像标记并通过 `heif_track_add_reference_to_track` 显式添加 `prem`。两端均读到正确引用。原版对 900 帧的 `heif_image_is_premultiplied_alpha` 均返回 0。使用该版本的消费者应检查轨道引用，避免再次预乘。封面的预乘标记单独核对。
- `push_frame_with_depth` 接收与主图同尺寸、位深独立的 I400、I400p10 或 I400p12 数据。深度固定无损，允许省略 Alpha。74 份 Rust 深度动画中有 38 份同时带预乘 Alpha。三轨按显示帧共享时长，独立排空及写入同步表。HEIC 的重排和 `ctts` 偏移按轨道独立处理。[共享测试](../crates/native/sequence_encode_tests.rs)另验混合位深、跨轮定位、布局重试和 HEIC 开放 GOP。本批仅验证原始深度值。[P10.15](sequence-depth.zh-CN.md) 另支持相机内参、固定标定与距离换算。
- 原版的 [heif_context_add_visual_sequence_track](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/api/libheif/heif_sequences.cc#L515-L531) 只允许 `pict` 和 `vide`。实测两种格式传 `auxv` 都返回参数错误。6 份 `reference-retag` 对照先由原版将深度数据编码到自动生成的单色 Alpha 轨，再等长替换该轨 `auxi` 的类型。AVIF 将 `alpha` 改为 `depth`，HEIC 将 `auxid:1` 改为 `auxid:2`。压缩数据、引用、位置和时间表均不变。这组验证反向读取，不能证明原版能直接编码深度轨。

## 无损编码的源像素差异

Rust 写入的 110 份文件均逐样本恢复输入。调试时发现 x265 4.1 单列 CTU 的低延迟预测也可能改变边缘像素。[Rust 的 x265 适配层](../crates/heif-heic/src/x265.c)将此前 B 帧的处理扩展到无损帧间编码，能拆分时使用两列，最小 CTU 时将整数像素搜索范围设为零。

原版直接写出的 8 份 10 位 HEIC 每份有 11 个 Alpha 样本与输入不同，涉及第 5、6 帧，共 13 个字节。另有 1 份 8 位 HEIC 改标对照在第 7 帧有 4 个深度样本不同。帧号从 0 开始。两端读取同一文件得到完全相同的结果。在对应的预乘封面用例中，给原版主编码器传入 `x265:ctu=32` 后，这些辅助平面的偏差仍可复现。未修改原版库。

## 复跑

沿用 [P10.8 构建环境](sequence-encode.zh-CN.md#复跑)，Linux x86-64 小端，libheif 1.23.7、libde265 1.1.3、x265 4.1、libaom 3.12.1 和 dav1d 1.5.1。动画对照全部本地生成。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/auxiliary.py --check
cargo test --locked -p heif-core --test sequence_writer
cargo test --locked -p heif-heic -p heif-avif --features encode --lib sequence_encode
```

[106 份公开 HEIC](heic-public.zh-CN.md) 和 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)另行回归，12 张结果表与 P10.10 逐字节一致。保留原有的异常输入和格式差异。
