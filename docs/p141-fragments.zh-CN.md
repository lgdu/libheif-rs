# P14.1 分片再切片与音视频起播

已有分片现在可以直接交给 `SequenceMovie` 再切片。普通首段加分片、空样本表加分片均可输入。全部验证使用临时生成的媒体，仓库只保留测试程序和结果表。

## 选择切点

| 场景 | 内存输出 | 流式输出 | 切点条件 |
|---|---|---|---|
| 按时间分窗，允许依赖前片 | `to_fragmented` | `write_fragmented` | 按各轨 DTS 分窗 |
| 单独起播视觉轨 | `to_sync_fragmented` | `write_sync_fragmented` | 主图、Alpha、深度等活动视觉轨都在同一 DTS 有可重启的样本 |
| 同时起播视觉和音频轨 | `to_joint_sync_fragmented` | `write_joint_sync_fragmented` | 还要恰逢每条活动音轨中无预卷依赖的同步包 |

所有间隔均用电影刻度，按应用编辑之前的物理解码时间比较。同步模式从上一次实际切点重新计时。没有共同切点时合并分片，超过单片的 65,536 包或 1 GiB 媒体上限则报错。流式写出发生错误时应丢弃部分输出。

HEVC 现在允许没有前导画面、没有跨界显示重排的 CRA。每个候选点都检查到下一个 IRAP 或描述切换。即使合成时间被抹平，后续的 RADL、RASL 或前导依赖标记仍会阻止切分。保留需依赖上一片的前导画面和所有物理包。BLA、分层 HEVC 和需要丢帧才能独立播放的切点继续保守处理。

同步切点还需满足一项变帧率约束。切点的归一化 PTS 必须等于此前全部可见样本的解码时长之和，避免单独打开一片时算错末帧时长。HEVC 非输出样本只推进 DTS。例子中一帧本应显示 13 个刻度，随后有一个 5 刻度的非输出包，下一张图片的 DTS 为 15。若在此处切开，第一片只能推断出 10 刻度。写入器会保留这次片内描述切换，等下一处满足条件的同步点再切。

`FragmentWindow::visual_group` 和同步写入器共用起点及前导检查。对任意外来分片，窗口只能检查已接收数据，无法推断下一片是否还有前导画面或跨片的变帧率偏移。建议以验证过的同步切点分组。测试还覆盖从逐包读取切换到下一组 CRA 解码、恢复检查点、拒绝部分读过的组及拒绝伪同步标记。

## 音频依赖

- `recovery_groups(track_id)` 同时返回 `roll` 和 `prol`，按 FourCC 排序，组内为物理解码顺序。分片可以使用全局或局部描述。缺失值与显式零距离分开保留。原单组接口 `recovery_distances` 遇到多组会报告不支持。
- `audio_preroll(track_id, target)` 取各组所需的最大回看距离，返回从首个预卷包到目标包之前的半开区间。调用方先送入这些包并丢弃对应输出，再解码目标包。预卷可跨片。显式零距离返回空区间，未声明返回 `None`。起点不足、跨描述、正向恢复或依赖其他包的起点均报错。
- 音视频联合切片要求各活动音轨在切点有同步包。已知 16 位 PCM 或显式零距离可以通过，任何非零恢复距离都会否决切点。缺少恢复信号的压缩音频会让分片合并。采样级剪辑、编码器延迟和尾部填充继续由 `audio_windows` 单独处理。

## 重封装保留范围

- 保留原始 `trun` 依赖标志、同步点和合成偏移。版本或描述变化时另起 `traf`。普通首段的时长按完整输入重新核算，开放编辑按完整时间轴解析。
- 各 `saiz` 和 `saio` 流在自己的地址空间取包，跨原分片合并后再生成偏移。分片内的恢复描述重新编号，同时支持复制为普通音轨。过期的 `sidx`、`mfra` 和原分段品牌盒不会沿用。
- 封面允许一个项目引用多个本地范围，可跨多个 `mdat`。按声明顺序重排引用范围并修正 `iloc`，跳过中间未引用的字节。保留 32 或 64 位地址字段。只支持文件偏移构造，拒绝外部引用、越界和无长度的范围。封面数据总量上限为 256 MiB。
- 加密、非音频恢复组、无法重写的未知分片扩展不做静默丢弃。重切片仍要求能访问完整输入。仅向前收包或解码时可使用 `FragmentWindow`。与原版 libheif 1.23.7 互读仍需普通文件，参见[普通文件导出对照](p141c.zh-CN.md)。

## x86-64 上的 FFmpeg 对照

用 FFmpeg 7.1.5 生成 4 份 128×96、12 fps 的视频。先按 125 ms 切片，再以 250 ms 为目标重切。结果与直接从普通文件按共同视觉同步点切片逐字节一致。每个输出片仅拼接初始化段，在独立进程中启动 FFmpeg。另在完整输出中定位到各片的首个非 I 帧。

| [码流](p141f/independent.csv) | 切点，按解码序号 | 独立解码 YUV 一致 | 片内定位一致 |
|---|---|---:|---:|
| HEVC 闭合 GOP | 0、8、16、24 | 30/30 | 4/4 |
| HEVC 开放 GOP，带前导画面 | 0 | 30/30 | 1/1 |
| AV1 变长 GOP | 0、5、14、21、25 | 30/30 | 5/5 |
| HEVC 开放 GOP，后 3 个同步点为无前导 CRA | 0、8、16、24 | 30/30 | 4/4 |

另用 HEVC、AV1 各配一条 48 kHz 单声道 AAC-LC 音轨，输入分别为普通文件、普通首段加分片和延迟初始化的分片。先切成 125 ms，再重切为 400 ms。对照[六份输入](p141f/refragment.csv)的 72 个视频包和 570 个音频包，逐轨核对压缩字节、物理时间、同步点、描述号、显示时长与音频窗口。FFprobe 关闭编辑解释后复核各包的时间、大小和同步标记。

音频使用固定种子的噪声并关闭 AAC 的感知噪声替代。对声明了预卷的 13 个内部切点，各用独立进程多送入 1 个预卷包，丢弃相应输出，随后最多 3 个包的 16 位 PCM 与顺序解码逐字节相同。延迟初始化样本没有声明恢复组，未把其切点计为可独立重启。该测试未覆盖其他音频编码、所有 AAC 配置或任意编辑后的播放器输出。

## 原版 C 客户端读回

同样四种 GOP 另生成 64×64 视频，使用 libheif 1.23.7 的头文件与动态库，HEVC 后端为 libde265 1.1.3。[逐组结果](p141f/ordinary.csv)比较普通源文件和经过两次切片、再由 `export_for_player` 导出的普通文件。两者经原版读取的 120 个物理包在数量、总时长、字节数及逐包摘要上均一致。直接打开空样本表分片时，原版四组均返回 `2/0`。

| GOP | 原版读取普通源文件 | 原版读取重切后导出的普通文件 | 两侧原版输出像素一致 | FFmpeg 完整读回一致 |
|---|---:|---:|---:|---:|
| HEVC 闭合，含 B 帧 | 26/30 | 26/30 | 26 | 30/30 |
| HEVC 开放，含 B 帧 | 29/30 | 29/30 | 29 | 30/30 |
| AV1 变长 | 30/30 | 30/30 | 30 | 30/30 |
| HEVC 开放，无前导 CRA | 30/30 | 30/30 | 30 | 30/30 |

原版在两组含 B 帧的源文件与导出文件上都提前以 `7/0` 结束。可对照的 115 帧 YUV 逐字节相同，其余 5 帧只用 FFmpeg 核验。上表独立于 128×96 的逐片试验。

## 上游变帧率用例的组块前提

[未适配的条件测试](p142-conditional.csv)中，`sequence_vfr_durations.cc` 的两个用例在第 190 行失败。原版造样函数要求 `stco` 只有一个条目，才能把首样本从整块拆出。Rust 默认把三个连续样本各写成一块，原版造样函数在解码前就返回失败。两种布局均可表示相同的三帧。

[外部测试适配器](../benchmarks/sequence/p141/vfr_layout.hpp)只在这些用例生成测试文件时生效。它检查三个样本共用一个描述，按 `stsz` 验证各包在同一个 `mdat` 内紧邻，然后临时将 `stsc` 和 `stco` 合并成一块。多出的八字节写成空 `free` 盒，样本与时间表保持不变。原版单块输入原样转交。随后执行原版拆块和复制描述的函数。测试源文件、所有断言、库的写入默认值均保持不变。

[同一程序分别加载两套库](p141f/vfr-layout.csv)，每套均通过全部 3 个用例和 1,466 个断言，未跳过。每侧共 8 次进入造样函数。覆盖 AV1 同描述及异描述的跨块切换，FFmpeg 解码 AV1、HEVC 的短流、帧间编码与异描述切换，1 轮和 2 轮播放以及忽略编辑列表。按上游断言检查 100、250、400 的时长顺序和 RGB 灰阶，短流仅检查单帧时长。两条原始失败仍保留在条件测试表，适配后的结果单列。

## 复现

需要含 x265、libaom、AAC 的 FFmpeg、FFprobe 和 Rust 工具链。不同 FFmpeg 版本生成的 GOP 与分片可能不同，重新生成时可省略 `--check`。

```sh
cargo test --locked -p heif-core --test fragment_sync --test fragment_write --test fragment_edits --test fragment_metadata --test fragment_stream --test fragment_read --test audio
python3 benchmarks/sequence/p141/independent.py --cra --work target/p141f --check docs/p141f/independent.csv
python3 benchmarks/sequence/p141/refragment.py --work target/p141f --check docs/p141f/refragment.csv
prefix="$PWD/target/libheif-bench/install"
export LD_LIBRARY_PATH="$prefix/lib:$PWD/target/de265-compare/upstream/de265-install/lib"
cc -std=c11 -I"$prefix/include" benchmarks/sequence/p141/client.c -L"$prefix/lib" -lheif -o target/p141f/client
python3 benchmarks/sequence/p141/independent.py --cra --work target/p141f --client target/p141f/client --check docs/p141f/ordinary.csv
```

变帧率对照需要 P14.2 使用的上游源码树、原版和 Rust 的 `libheif.so.1`、兼容的 FFmpeg 解码插件及其依赖。下例沿用 P14.2 的本地构建目录，可另传 `--catch-object target/p142/panel/catch_amalgamated.cpp.o` 复用已编译的 Catch2。

```sh
python3 benchmarks/sequence/p141/vfr_layout.py \
  --prefix target/libheif-bench/install --source target/libheif-bench/libheif-1.23.7 \
  --original target/p129/oracle/libheif/libheif.so.1 --rust target/p142/installed/libheif.so.1 \
  --plugins target/p142/stage/lib/libheif --check docs/p141f/vfr-layout.csv
```
