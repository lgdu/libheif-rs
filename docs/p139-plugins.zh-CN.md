# P13.9 外部 AV1 解码插件

本地 Linux x86-64 使用 libheif 1.23.7 公开头文件和 libaom 3.12.1。[Ubuntu 双平台复测](https://github.com/lgdu/libheif-rs/actions/runs/52057834948)使用 libaom 3.8.2，[12 组结果](p13-plugin.csv)在每个平台均通过。独立编写的 [C 测试插件](../benchmarks/c-api/p139_plugin.c) 直接调用 libaom，不使用上游的插件实现。分别编译解码插件 ABI v5 和 v6。每个插件和同一份 C 客户端分别连接开启插件加载的原版动态库和 Rust 动态库，核对实际加载的库文件、插件 ID 和回调次数。

| 条件 | 组合数 | 对照结果 |
|---|---:|---|
| 两版插件 × 两个写端 × 两个读端 | 8 | 全部匹配原版三平面的可见像素摘要 |
| 两版插件缺少 `new_decoder` × 两个读端 | 4 | 均可加载、枚举，解码返回 11/6003，无图像，无解码器实例 |

两份输入由原版和 Rust 分别加载上游 AOM 编码插件写出，均为 64×64、8 位 4:2:0 的合成 AVIF。本地按行拼接 Y、Cb、Cr 后的 SHA-256 为 `02ccaa3d8f97835cdc456306bf768d7413ec188158d08d45e0d3054c143fcfa9`。插件优先级为 1，通过 `decoder_id` 指定，检查严格模式、2 个编解码线程和 8192 像素上限。刷新后第一次取帧故意不给图，第二次交付实际解码结果。每次正向解码均创建和销毁一个实例。

初测发现即使提供了 `new_decoder2`，原版也将缺少旧入口 `new_decoder` 的插件视作占位插件。Rust 曾直接调用新入口，现已对齐原版的解码时检查。缺失其他必需回调、第三方任意二进制、并发卸载、序列与多帧排空不在本项结论内。客户端额外持有模块句柄直到 `heif_deinit`，以便读取回调计数。

## 复现

在同一 `C_API_WORK` 下按 [native.sh](../benchmarks/c-api/native.sh) 的 `optional` 步骤生成两份输入和原版摘要，之后执行 `review` 或单独运行下列脚本。使用自定义库路径时设置 `LIBHEIF_PREFIX`、`LIBHEIF_EXTRA` 和 `LIBHEIF_RUST`。

```bash
bash benchmarks/c-api/p139_plugin.sh
```

脚本输出 `$C_API_WORK/p13-plugin.csv`，逐次比对本机原版摘要。已有的 `plugins.c` 覆盖进程内注册，`p134_plugins.c` 和 `p136.c` 使用上游 AOM 模块，`p138.c` 检查插件目录、版本和加载行为。此项补充独立实现的解码插件对照。
