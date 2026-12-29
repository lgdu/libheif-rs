# P19.3　插件并发与可重建的 Linux 开发包

[双平台任务](https://github.com/lgdu/libheif-rs/actions/runs/52514183082) · [源码 b66662b](https://github.com/lgdu/libheif-rs/tree/b66662b080d6706baa2fca7c2b29c57898f0c35a) · [离线构建清单](p19/distribution/offline.csv)

## 加载、卸载和保留会话

旧实现允许两个线程在注册表尚无记录时同时调用同一个模块的全局初始化函数。另一个触发条件是旧会话仍在使用模块，程序先卸载最后一个可见引用，再重新加载。[C 客户端](../benchmarks/c-api/p193_plugins.c)在 x86-64 上分别用 [P18 离线开发包](p18/offline.csv)和本地保留的 P18 自动发现构建复现了重复初始化。后者的动态库 SHA-256 为 `ca7f74eb9df9aea54074ad294b83140af1e90649d66378f05ffe9891999b0d16`。

[注册表](../crates/heif-capi/src/plugins/registry.rs)现在先按插件表与模块信息的地址预留位置，再调用初始化函数。其他线程复用同一次初始化。卸载最后一个加载引用会立即停止枚举该插件，当前会话仍可继续工作。重新加载会复用会话保留的模块。所有持有者均释放后，才执行一次全局清理。执行插件回调和卸载动态库时不持有注册表锁。

每轮先嵌套调用两次 `heif_init` 并释放一次，核对自动发现开关。随后 8 个线程并发扫描两个含空格的目录、各自的父目录别名，或按文件名直接加载同一对编码器。客户端核对每个模块的地址与描述符唯一，创建两个会话，再让线程并发卸载。客户端读写旧会话的质量参数，重载两个模块，创建新会话，先后释放旧会话和新会话，用 `RTLD_NOLOAD` 确认最终卸载。初始化回调会重新查询描述符，检查未完成初始化的模块没有提前可见。

| 构建 | 每台机器轮数 | 每轮工作线程 | 初始化 / 清理 | 编码会话 |
|---|---:|---:|---:|---:|
| Cargo 默认，仅显式加载 | 16 | 8 | 32 / 32 | 64 |
| 启用 `plugin-discovery` | 16 | 8 | 32 / 32 | 64 |

[ARM64](p19/distribution/aarch64-plugins.csv) 和 [x86-64](p19/distribution/x86_64-plugins.csv) 均在两台独立虚机执行，计数按每台机器、每种构建单列。x86-64 开发包另在本地解压后，用随包头文件编译同一客户端，连续 5 次通过默认模式的全部 16 轮。这里验证的是已创建会话的存活期。跨线程传递尚未用于创建会话的裸描述符时，调用方仍应保证插件有效。

## 分开核对后端

[后端测试](../benchmarks/c-api/p193_plugins.sh)使用原版 libheif 1.23.7 的 libaom 插件源码。默认构建显式加载编码器和解码器，四台机器均写出 984 字节的 AVIF，回读 YUV 的 SHA-256 均为 `02ccaa3d8f97835cdc456306bf768d7413ec188158d08d45e0d3054c143fcfa9`。只设置 `LIBHEIF_PLUGIN_PATH` 时，默认库拒绝选择外部 `aom` 解码器，内置 `dav1d` 可以解码。启用自动发现后，外部 `aom` 解码器可以通过 ID 选用。两条路径解码上游 `examples/example.avif` 均得到 800 × 533，逐行去除填充后的 RGBA FNV-1a 为 `fa6ee36f0fba9dfd`。

此处离线开发包专用于复核 C ABI，链接原版 libde265 1.1.3，归档只包含默认的显式加载库。自动发现构建另外核对 [ARM64](p19/distribution/aarch64-discovery.sha256) 和 [x86-64](p19/distribution/x86_64-discovery.sha256) 的动态库摘要。[发行 SDK](../tools/release/linux-sdk.sh) 继续默认使用随包的 libde265-rs，按独立的[发行验收流程](../.github/workflows/release-sdk.yml)测试。

## 从历史软件源在不同机器上重建

[工作流](../.github/workflows/p19-sdk.yml)在两个架构各分配两台 GitHub 托管虚机。四台机器分别从 [2026-12-27 00:00 UTC 快照](https://snapshot.ubuntu.com/ubuntu/20261227T000000Z/)解析并下载依赖。每台都在安装前校验 Ubuntu 发行签名、三个 InRelease 文件的固定 SHA-256 和各软件包摘要。[快照脚本](../benchmarks/c-api/p193_snapshot.sh)固定分批更新的选择，停用其他镜像来源。Ubuntu 24.04 基础镜像按摘要拉取，Rust 固定 1.85.0，Cargo 使用锁文件和本地依赖副本。

构建阶段在全新、禁网的容器内进行。每台机器独立安装依赖、编译原版 libde265 与 libheif、构建 Rust 库、移动开发包后运行 C 客户端。然后构建可选插件版本。两台同架构机器逐文件比较整个输出目录，涵盖输入清单、安装清单、SDK 归档、可选库摘要和插件测试记录。

| 平台 | 下载的 deb | 含基础镜像的安装包 | 固定依赖 | 稳定导出 | 两台机器的 SDK |
|---|---:|---:|---:|---:|---|
| ARM64 | [114](p19/distribution/aarch64-inputs.sha256) | [202](p19/distribution/aarch64-installed.txt) | [22](p19/distribution/aarch64-packages.lock) | 466 | 字节一致 |
| x86-64 | [115](p19/distribution/x86_64-inputs.sha256) | [203](p19/distribution/x86_64-installed.txt) | [22](p19/distribution/x86_64-packages.lock) | 466 | 字节一致 |

本次验证了在快照日期之后恢复指定历史软件源，以及同一次任务中异机重建的一致性。后续跨日期复跑仍依赖外部历史源、镜像、工具链和源码包可用。仓库只保留摘要与清单。任务制品保留 10 天。

## 复核

可在指向同一提交的分支或标签上手动运行 `p19-sdk.yml`。下列命令复核原任务的四份制品。更换任务时一并更换提交和对照清单。

```bash
set -euo pipefail
check=$(mktemp -d)
gh run download 52514183082 --repo lgdu/libheif-rs --pattern '*-sdk-*' --dir "$check"
mkdir "$check/verified"
for arch in aarch64 x86_64; do
    diff -qr "$check/first-sdk-$arch" "$check/second-sdk-$arch"
    ln -s "$check/first-sdk-$arch" "$check/offline-sdk-$arch"
    cmp "$check/first-sdk-$arch/p193-plugins.csv" "docs/p19/distribution/$arch-plugins.csv"
    cmp "$check/first-sdk-$arch/discovery.sha256" "docs/p19/distribution/$arch-discovery.sha256"
done
python3 benchmarks/c-api/p183_report.py "$check" \
    --commit b66662b080d6706baa2fca7c2b29c57898f0c35a --output "$check/verified"
for file in "$check"/verified/*; do
    cmp "$file" "docs/p19/distribution/${file##*/}"
done
```
