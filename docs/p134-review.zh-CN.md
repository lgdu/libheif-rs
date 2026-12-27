# P13.4 公开 C 接口语义复核

> 本文记录 P13.4 时的状态。[P13.5](p135-review.zh-CN.md)已复核其中 123 个函数，修复先建轨道再建静图的统一 ID 及写入期间处理器类型的差异。当前状态以[接口矩阵](compatibility/api.csv)为准。

以 [P13.3 末次矩阵](https://github.com/lgdu/libheif-rs/blob/75fa08b/docs/compatibility/api.csv)中的 369 个部分实现函数为固定集合。[逐项复核表](c-review.csv)给出每个符号的声明、libheif 1.23.7 实现、Rust 导出位置、客户端和复核结论。完整历史证据见[公开接口矩阵](compatibility/api.csv)。17 项扩展声明和 4 项实验函数不计入稳定接口。

本轮把 37 项改为已验证，其中区域接口 14 项、序列对象与选项 13 项、图像字段 5 项、非压缩参数 3 项、偏振哨兵 2 项。加上先前的 97 项，466 项中 134 项已按表列契约验证，332 项仍有边界待验。字段读取函数的验证仅涵盖表中列出的条件。余下 332 项中，序列 49 项、分量 39 项、属性 35 项、颜色 28 项，共 151 项。可在逐项复核表按模块及验证状态筛选。

## 怎么读证据

- [动态引用清单](p134-imports.csv)由 `nm -D -u` 从实际链接的可执行文件提取。动态引用只证明客户端链接了符号。逐项判断还要结合对应函数实现、已有用例及新增的参数、错误、生命周期对照。没有将 369 项计为 369 组新增运行测试。
- [实际调用表](p134-calls.csv)逐函数记录原版默认构建、原版扩展构建和 Rust 库上执行过的客户端。默认构建观察到 352 项，扩展构建观察到 108 项，其中 17 项只在扩展构建上调用，合并去重后 369 项均有与 Rust 共用的客户端。两个构建都由 libheif 1.23.7 源码生成。
- [调用记录脚本](../benchmarks/c-api/p134_calls.py)单独重编测试客户端，在函数式宏内标记求值的调用表达式。地址查询和仅经函数指针的调用不计入。进程结束时按设备号与 inode 区分实际库。`relation_cases` 使用独立目录重编两个客户端，按套件及程序名记录。原始客户端仍独立运行，调用记录不参与判定像素相等。
- [原版声明](c-abi-symbols.csv)和 [Rust 导出](c-abi-rust.csv)检查二进制接口。[复核脚本](../tools/compatibility/review.py)从校验过的上游发行包定位定义，包含宏展开入口和不同构建分支。Rust 路径指向源文件的函数或导出宏参数。
- C 和 C++ 客户端用原版头文件和链接库编译一次，启动独立进程切换 `libheif.so.1`。C++ 使用上游 `heif_cxx.h`，未封装的调用使用 C 接口。默认原版与额外启用插件和非压缩编解码器的原版分开。两种架构分别比较同机的参考实现和 Rust 库。

## 新增对照

| 专项 | 每个平台的检查范围 | 仍需区分的行为 |
|---|---|---|
| [轨道](p134-tracks.csv) | HEIC 与 AVIF 各含不透明和透明样例，两库分别写入，12 种输入或读取模式。96 组含 24 组 C++ 和 72 组 C，比较 512 帧的可见平面摘要与时长，另核对 URI 样本和终止码 | 不含通用音轨和分片影片 |
| [外置 AOM 插件](p134-plugins.csv) | 8 种源，34 组输出，两种写入库、两种读取库、C 和 C++ 各一次，共 272 次。对照颜色空间、色度、尺寸、位深和可见行 SHA-256 | 比较同机解码结果，不要求不同架构的编码字节相同 |
| [资源限制](p134-limits.csv) | 46 行边界，覆盖分量、瓦片、像素字节数、Bayer、偏振、坏点、传感器校正、时间线和表顺序。另保留[原有 50 行](c-limits.csv) | 逻辑预算不含全部临时缓冲和外部编解码器内存 |
| [C++ 契约](p134-contract.csv) | 78 条观察值。包括 25 对序列选项版本、9 对非压缩参数版本、哨兵、时长、区域、蒙版和错误处理 | 检查主码、子码和适用的输出状态，错误文案不作逐字约束 |

**ID 与播放。** `unif` 使用统一编号。先建静图，再建两条视觉轨和两条 URI 轨时，首次写入透明帧才分配 Alpha 轨 ID。按数值枚举 ID，默认视觉轨按文件顺序选取。测试包含稀疏 ID 70001、重复 `cdsc` 及三档引用数组容量。先建轨再追加静图导致编号碰撞时仍拒绝写出。原版写出前新建轨道的处理器类型可为零，Rust 给出实际类型。类型一致性在重读后校验。

**编辑列表。** C 接口复现原版对完整循环的识别和对其他合法列表的回退。单条等时基、覆盖完整媒体的重复项按整轮读取，剩余不足一轮不输出。未识别的列表按媒体顺序读一次，包括本轮的倒放、空白段和停帧样例。逐次切换忽略编辑列表、同轨多句柄共享位置、零完整轮次与受限无限循环均分开检查。Rust 原生播放仍按自身编辑时间线执行。

**颜色和错误。** 外置 AOM 编码前按插件协商目标布局，分别处理透明平面和保留或丢弃 Alpha。对照单色、RGB、RGBA、4:2:0、4:2:2、4:4:4、10 位大端输入与小端宽字输出。该轮未覆盖混合编解码器辅助图、任意插件 RGB 布局和独立 `mask` 编码器。后续新增[混合编码关系](p137.zh-CN.md)和[独立蒙版](p13-mask.csv)。区域蒙版覆盖跨字节行、错误长度、无 Y 通道和缺失坐标。无效内联数据清空输出句柄。多边形和折线可交叉查询点数组，[后续复核](p136.zh-CN.md)区分内存中的退化路径和写入文件时的最小点数限制。

**预算与诊断。** 双轨示例含三帧和三个元数据包，表的单块临界值为 144 字节，累计为 536 字节。预算留在上下文，后续解码与存活表共享上限。默认 AV1 操作点先检查码流尺寸，`truncated_elementary_stream.avif` 两端均在解码时返回 6/1000。非默认空间层继续按所选输出检查。

## 双平台回归

[原生工作流](https://github.com/lgdu/libheif-rs/actions/runs/52043694973)使用 [a3eb145](https://github.com/lgdu/libheif-rs/tree/a3eb145b2d566944f91ae1a93ad6fcfdc8c70d74)。[接口专项汇总](p13-review.csv)与[公开集汇总](p13-native.csv)按架构分列。下表的数字均按单个平台计算。

| [主图记录](c-read.csv) | 像素与属性一致 | 双方拒读 | 仅 Rust 成功 | 仅原版成功 |
|---|---:|---:|---:|---:|
| 106 份 HEIC | 103 | 3 | 0 | 0 |
| 251 份官方 AVIF | 247 | 3 | 1 | 0 |

[公开动画](c-sequences-public.csv)共 24 帧 HEIC、95 帧 AVIF，YUV 和时长全部一致。[安装后的工具](p13-cli-public.csv)核对 357 份头信息和 351 份平面输出。`colors-animated-8bpc-audio.avif` 的 C 枚举按原版忽略音轨，`heif-info` 文本已完全相同。`quebec_3layer_op2.avif` 仅 Rust 解码成功，不计为像素一致。

本地 Linux x86-64 另跑全量[目录和 C++ 读取](c-catalog.csv)、[两版回调流](c-stream.csv)、[九种输出](c-planes.csv)和[区域](c-areas-public.csv)。350 份共同解码成功的文件对应 3,150 组平面输出一致。6 份共同拒读中，5 份目录检查的失败阶段与错误码相同。`broken-truncated.heic` 在两侧均报 2/100，Rust 内存入口在读入时发现数据不足，原版在解码时发现。两版回调流在双方都到解码时才报错。

## 复测

在 Linux 上准备 [P13 工作流](../.github/workflows/p13-linux.yml)所列依赖后，从仓库根目录执行以下命令。公开素材在本地按固定清单下载，不进入结果表。

```bash
bash benchmarks/c-api/native.sh reference
bash benchmarks/c-api/native.sh clients
bash benchmarks/c-api/native.sh optional
DOWNLOAD_PUBLIC=1 bash benchmarks/c-api/native.sh public
python3 benchmarks/c-api/p134_calls.py
python3 tools/compatibility/matrix.py --check --library target/libheif-bench/install/lib/libheif.so
python3 -m unittest discover -s tools/compatibility
```

`optional` 包含四项新增对照与动态引用检查。下载两个工作流报告目录后可执行 `python3 benchmarks/c-api/p134.py --compare target/reports --output target/summary` 复核。
