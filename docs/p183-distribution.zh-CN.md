# P18.3　安装、插件和应用互读

[Linux 开发包清单](p18/candidates.csv) · [双架构验收任务](https://github.com/lgdu/libheif-rs/actions/runs/52188275993) · [macOS 与 Windows](https://github.com/lgdu/libheif-rs/actions/runs/52188270294) · [离线重建](https://github.com/lgdu/libheif-rs/actions/runs/52188284310)

## 实际交付的 Linux 开发包

两份包从 [a7ed536](https://github.com/lgdu/libheif-rs/tree/a7ed5365054ffe8af2c448f411e3424ba3d4e781) 构建。Ubuntu 24.04 目标为 x86-64 和 ARM64。随包的 COMMIT 标明源码，BUILD.txt 标明编译器。每份校验 42 个文件、466 个稳定导出符号和 9 项运行库摘要。按[隔离安装说明](p171-distribution.zh-CN.md)操作，检查依赖和 SONAME 后再加载。

| 构建 | 含义与适用范围 |
|---|---|
| 随包动态库 | Rust 1.101.0，原版 libde265 1.1.3、dav1d 1.4.1、libaom 3.8.2、x265 3.5，依赖外部共享库，包含显式插件加载 |
| 两台自持机的解码基准 | 对照原版 libheif 1.23.7，HEIC 同时测原版和 Rust 两个后端，AVIF 固定 dav1d 1.0.0 |
| 离线重建实验 | 固定 Rust 1.85.0 和独立捕获的发行包集合，只在同一架构、同一输入快照下比对两次构建 |

## 多目录与平台客户端

[多目录 C 客户端](../benchmarks/c-api/p183_paths.c)使用两个真正的外部编码器模块。依次扫描两个名称含空格的目录、同一路径的父目录别名，再按文件名直接加载。相同模块返回同一地址，三份引用共用一个描述符。两次切换加载与卸载顺序。卸载最后一份引用后描述符消失，已经创建的会话仍可设置质量并释放。原有缺失相邻依赖的失败、恢复和三轮热卸载也保留。自动发现与并发卸载的交错尚未覆盖。

[上游应用脚本](../benchmarks/c-api/p161_native.sh)用未修改的 1.23.7 源文件编译 heif-info 和 heif-dec，链接到 Rust 实现。heif-dec 用上游 Y4M 写入器输出原生平面，四个文件均与本地同一程序动态链接原版得到的 SHA-256 相同。输入涵盖含两张图的 HEIC、800×533 AVIF 和 1024×1024 四块 HEIC。macOS 26 ARM64 和 Windows 2025 UCRT64 均通过这四项，以及 [P17 单目录](../benchmarks/c-api/p171_native.sh)和本轮多目录测试。macOS 另验 framework 和 dylib 的客户端链接，Windows 验证 DLL。Y4M 结果只覆盖该写入器。

## 安装后的回读与编码

在 x86-64 上解包并移动 SDK 后，保留应用程序和输入，仅切换动态库。复测 106 份 HEIC、251 份 AVIF。714 份对照记录与[原有逐文件表](p16/apps.csv)的最终状态和摘要逐字节一致。

| 应用 | 两端成功且输出相同 | 双方拒读 | 仅 Rust 读出 | 仅原版读出 |
|---|---:|---:|---:|---:|
| ImageMagick | 351 | 5 | 1 | 0 |
| libvips | 341 | 15 | 1 | 0 |

另复核 [48 个分块增益图文件](p16/gain.csv)和新旧共享库切换。[四项实际应用编码](p18/sdk-write.csv)中三个文件字节相同。libvips AVIF 为 Rust 1,304 字节、原版 1,372 字节，差异与 P17 相同。开发包编译所用的 libaom 3.8.2 头文件缺少自动分块控制，详见[码流对照](p161.zh-CN.md#最终开发包与-av1-瓦片)。编码不设速度或内存门槛。

## 依赖与再分发

项目代码采用 [LGPL-3.0-or-later](../LICENSE)。Linux 包含上游头文件及其许可，未捆绑上述动态编解码器。重新分发前须按实际链接方式和所用构建分别核对源码、修改声明及重新链接等义务。

- libde265 使用 LGPL，x265 提供 GPL 和商业授权选择。若分发包含 x265 的组合，应依据所选授权复核整个组合的许可要求。
- libaom 与 dav1d 采用宽松许可。浏览器软件包另外使用 libde265-rs，随包提供源码与许可。请核对具体版本的版权声明。
- 实验 ABI、自动插件发现、FFmpeg、JPEG 2000、HTJ2K、AVC、VVC 等额外路径依赖相应构建选项与外部组件。FFmpeg 的许可随启用组件改变。另见[配置清单](p15/options.csv)。
- 软件许可与适用地区的编解码专利授权分别评估。这里的产物供开发验证，未发布系统替换包或正式发行版。

## 同一软件源快照的离线重建

[重建任务](../.github/workflows/p18-sdk.yml)先解析一次 Ubuntu 24.04 基础镜像的仓库摘要和架构 ID。APT 验证发行签名并取得依赖，主机按 Cargo.lock 准备 Rust 依赖及两个上游源码包。[容器脚本](../benchmarks/c-api/p183_snapshot.sh)复核归档和输入摘要，再在两个没有网络的全新容器中分别从空包缓存开始安装。输入快照和编译器只读挂载，安装目录、编译缓存和成品目录分离。两次都从源代码编译 libde265、libheif 与 Rust 动态库，运行重建及搬迁后的客户端，并比较整个结果目录。保留安装清单及输入摘要，未将系统软件包或工具链归档到仓库。

| 平台 | 下载的 deb | 含基础镜像的安装包数 | 逐个核对的构建与运行依赖 | 两次 SDK 归档 |
|---|---:|---:|---:|---|
| ARM64 | 114 | 202 | 22 | 字节一致 |
| x86-64 | 115 | 203 | 22 | 字节一致 |

[离线归档摘要](p18/offline.csv)及两份锁文件包含精确版本、架构、上游源码摘要和运行库到提供包的映射。两个架构分别核对 466 个稳定符号。重放要求持有该次捕获的软件源、基础镜像和工具链。在其他日期重新解析 Ubuntu 软件源可能得到不同包版本。Rust 1.85.0 的重建产物和 Rust 1.101.0 的应用回归包分别计数。

| 平台 | 软件包锁 | 安装清单 | 输入校验值 |
|---|---|---|---|
| ARM64 | [22 项](p18/aarch64-packages.lock) | [202 项](p18/aarch64-installed.txt) | [SHA-256](p18/aarch64-inputs.sha256) |
| x86-64 | [22 项](p18/x86_64-packages.lock) | [203 项](p18/x86_64-installed.txt) | [SHA-256](p18/x86_64-inputs.sha256) |

下载并解压同一任务的两个 offline-sdk 归档，将其放入以制品名命名的子目录后运行[校验脚本](../benchmarks/c-api/p183_report.py)。

```sh
mkdir -p "$CHECK"
python3 benchmarks/c-api/p183_report.py "$ARTIFACTS" \
    --commit a7ed5365054ffe8af2c448f411e3424ba3d4e781 --output "$CHECK"
cmp "$CHECK/offline.csv" docs/p18/offline.csv
```

本地另行提取 x86-64 离线实验包，重跑上游应用、解码器选择、单目录依赖失败和多目录插件测试。四项编码输出、文件摘要与两个应用的像素摘要也都匹配[常规开发包记录](p18/sdk-write.csv)。
