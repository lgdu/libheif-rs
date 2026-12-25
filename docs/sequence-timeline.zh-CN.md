# P10.12　HEIC 和 AVIF 动画的播放时间轴

**Rust 按独立的分数计算验证了 144 份文件、1,452 个显示帧和 8,712 次跳转。** 同一文件在 libheif 1.23.7 与 FFmpeg 7.1.5 中关闭编辑列表时，原始样本全部吻合。开启编辑列表后，两者都只能完整复现这批文件中 12 份未剪辑的对照。需要在这两种播放器中保持速度和末轮时长的连续动画，可把播放结果直接写进样本表。

[逐文件对照](sequence-timeline.csv) · [复跑程序](../benchmarks/sequence/timeline.py) · [时间轴实现](../crates/heif-core/src/sequence/edits.rs) · [兼容性矩阵](compatibility.zh-CN.md)

## 对照结果

| 检查对象 | Rust | libheif | FFmpeg |
|---|---:|---:|---:|
| 原始媒体，每份 9 个物理样本 | 生成与索引 | 144/144 | 144/144 |
| 无编辑的直接播放，含 6 份切换位深 | 12/12 | 12/12 | 12/12 |
| 直接按编辑列表播放 | 132/132 | 0/132 | 0/132 |
| 将连续编辑展开成独立帧和时长，另计 | 生成样本表 | 84/84 | 84/84 |

144 份主测试文件来自 2 种格式 × 3 种初始位深 × 2 种描述布局 × 12 种时间轴。每个原始动画包含 9 个 64×64 的 4:2:0 无损样本，媒体时间依次为 40、40、17、83、31、31、31、20、41 毫秒。每 3 帧一组，组首可独立解码。72 份切换描述的文件使用 8→10→8、10→8→10 或 12→10→12 位。所有文件都在本地合成。

| 用例 | 播放内容 | 每份显示帧数 |
|---|---|---:|
| plain | 原始顺序，无编辑列表 | 9 |
| fraction | 600 Hz 电影时钟切两段，边界落在媒体刻度之间 | 5 |
| gap | 首段空白，中间再插入空白 | 7 |
| half / double | 0.5 倍或 2 倍，末帧按选段裁短 | 4 / 8 |
| dwell | 定格 57 毫秒后接正常片段 | 4 |
| ramp | 1.5、0.75、2 倍分段切换 | 9 |
| tail | 两个完整循环后仅播放 131 毫秒 | 22 |
| tail-boundary | 第二轮恰好停在第 3 帧的结束点 | 12 |
| tail-gap / tail-empty | 末轮停止在中间空白或起始空白 | 10 / 5 |
| combined | 分数边界、变速、空白、定格和部分末轮组合 | 26 |

[独立计算](../benchmarks/sequence/timeline.py)以 Python `Fraction` 求每个媒体区间与剪辑区间的交集，核对 Rust 的轮号、显示号、物理样本号、时间戳、时长、位深及原生 YUV 字节。1、4 线程分别解码。每帧逆序按帧号、首刻度和最后一个刻度各定位一次，再读后继帧。帧数不重复统计线程，跳转次数包含两个线程配置。

## 外部播放器的差异

- **libheif** 的公开接口给出每帧时长。对照检查帧顺序、逐平面字节和时长，无法从该接口直接取得独立 PTS。[原版播放逻辑](https://github.com/strukturag/libheif/blob/v1.23.7/libheif/sequences/track.cc#L1124-L1209)仅在同一时基、单条从 0 开始的全长循环编辑下计算重复次数，整数除法舍弃末轮余数。其他情况回到原始媒体时间轴。
- **FFmpeg** 使用 `-copyts` 和 `showinfo` 在输出格式转换之前记录 PTS、时长、像素格式与原生平面校验和。8 位全范围的 `yuvj420p` 按 8 位 4:2:0 识别。144 份各自的 9 个原始图像在格式与校验和组合上均可区分。关闭编辑时 1,296 个样本全部一致。开启后 114 份发生帧数或顺序差异，另有 18 份含多段编辑和位深切换的 HEIC 出现无法匹配原始样本的格式或校验和。表内 `pixels` 优先于帧数差异，不能据此判定原始码流损坏。
- **例子**　`tail` 需要显示 334 + 334 + 131 = 799 毫秒。Rust 给出 22 帧，最后一帧从原来的 83 毫秒裁到 34 毫秒。libheif 给出 18 帧，FFmpeg 给出 9 帧。`double` 最后一帧只有 0.5 毫秒，播放时基为 2,000 Hz，长度正好是 1 刻度。
- **展开对照**　[对照工具](../benchmarks/sequence/timeline.rs)另行生成相同源画面的独立帧，按 Rust 投影结果排列压缩样本并将播放时长写入 `stts`，去掉对 `elst` 的依赖。84 份连续编辑共 768 帧。两种播放器均按独立计算结果完整播放。空白段没有像素内容，48 份含空白的编辑不参与展开。实际含帧间预测的动画需要保留依赖关系，不能直接复制任意预测帧。

## 接口与边界

1. `track.timescale` 和 `samples()` 保留原始媒体刻度。播放帧的 `pts`、`duration` 及 `seek_timestamp` 使用 `decoder.timescale()` 或 `cursor.timescale()`。常规播放等于 `track.presentation_timescale()`，AVIF 选择 `ignore_edit_list` 时等于媒体时基。用整数公倍数精确表示电影片段和各倍率下的单个媒体刻度。单条单位速度全长编辑保留既有电影时钟舍入容差。播放时基或帧时长超出 `u32`、累计时间超出 `u64` 时返回限制错误。计算上限时，最后一轮只计入实际播放的时长。
2. `SequencePlays::Finite(n)` 包含不完整的末轮。`pass_duration`、`pass_frame_count`、`pass_frame_timing` 和 `pass_frame_at_pts` 使用从零开始的轮号。区间含起点、不含终点。空白中不返回图像。按时间戳跳转到空白或越界位置不改变游标。循环仅保存一轮索引和末轮边界。
3. `SequenceEncoder::set_edits` 和 `SequenceWriter::set_edits` 接收 `SequenceEditList`。`duration` 和末轮长度用电影刻度，`media_time` 用归一化媒体刻度，`None` 表示空白。`rate` 保存有符号 16.16 的原始位，65536 为正常速度，0 为定格。[P10.14](sequence-dynamic.zh-CN.md) 增加负速率倒放。
4. `SequenceWriter::finish_with_descriptions` 接收各轨独立的 `SequenceDescriptions`。`stsc` 按物理顺序引用从 1 开始的 `stsd` 编号。每轨最多 256 项，本批验证同编码格式、同显示尺寸。切换点必须独立，禁止重排跨越边界。首样本的配置仍可直接读取，后续使用 `sample_entry` 和 `sample_color`。高层像素编码器每次仍使用固定布局。
5. [共享测试](../crates/native/sequence_encode_tests.rs)覆盖颜色和 Alpha 在不同位置切换位深、AV1 延迟出帧、HEVC 分层 B 帧与 `ctts` v0、同步深度轨和末轮排空。[容器测试](../crates/heif-core/tests/sequence_writer.rs)覆盖越界索引、非同步切换和时基上限。

## 复跑

Linux x86-64，libheif 1.23.7、libde265 1.1.3、x265 4.1、dav1d 1.5.1、libaom 3.12.1、FFmpeg 7.1.5。将 Rust 读取端的 HEVC 解码库替换为 libde265-rs v0.1.2 正式版、保留原版对照后，144 行结果表逐字节相同。外部播放器的行为和日志格式可能随版本改变。

```bash
bash benchmarks/libheif/build.sh
bash benchmarks/sequence/build.sh
python3 benchmarks/sequence/timeline.py --check
cargo test --locked --workspace --all-features --test sequence --test sequence_writer
cargo test --locked -p heif-heic -p heif-avif --features encode --lib sequence_encode
```

[106 份 HEIC 清单](heic-public.zh-CN.md)和 [251 条官方 AVIF 路径](avif-sequence.zh-CN.md)另行回归，12 张结果表与 P10.11 逐字节相同，保留原有异常输入及格式差异。这些公开样本只能验证既有兼容性，新增编辑组合的验证来自上述合成文件。
