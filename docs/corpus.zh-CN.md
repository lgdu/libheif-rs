# 测试素材与自托管 runner

代码、工作流和图片可以分开存放。允许本地使用、允许上传到第三方、允许再分发、允许公开测试结果是四件事。按每份素材的授权和保密约定处理。代码采用的 LGPL 许可不会自动授予图片使用权。

## 现在就能跑的检查

将有权在这台机器上测试的图片放在仓库之外，单独建一个目录。以下命令只读取文件头，验证 `ftyp` 兼容性。

```sh
HEIF_CORPUS=/your/local/corpus cargo test --locked --test local_corpus -- --ignored --nocapture
```

程序只扫描该目录第一层的普通文件，识别大小写不限的 HEIC、HEIF、HIF 和 AVIF 后缀，跳过符号链接。每个文件最多读取 4,121 字节。只打印检查数量与拒绝数量。没有样本、遇到读取错误或无法识别文件头时，测试失败。该检查不解码图像，也不产生性能结论。

默认的 `cargo test` 和仓库 CI 均跳过这项测试。忽略规则只降低误提交概率，无法阻止程序读取文件。请始终分开存放照片和代码。

## 在本机测量性能

按[基准指南](benchmarks.zh-CN.md)构建后，显式传入本地目录。基准命令不会自动读取 `HEIF_CORPUS`。以下命令适用于同时包含 HEIC 和 AVIF 的目录。

```sh
python3 benchmarks/libheif/run.py --corpus /your/local/corpus
```

按[测量指南](benchmarks.zh-CN.md)编译 Rust 对照程序后，使用以下命令对比原版和 Rust 的解码。两个方向各自验收。按 [HEIC 支持范围](heic-decode.zh-CN.md)和 [AVIF 支持范围](avif-decode.zh-CN.md)预先分开样本，遇到不支持的图片或输出不一致时会停止整批测量。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --corpus /your/local/heic
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --corpus /your/local/avif
```

对比 [AVIF 编码](avif-encode.zh-CN.md)时，优先选用原始 RGB 图片。JPEG、PNG、PPM 使用 `--rgb-dir`。HEIC 或 AVIF 使用 `--corpus`，两端共享原版预解码后的同一份 RGB8。后一种测得的是再次压缩相对预解码像素的质量变化。文件大小对比使用当次生成的两份 AVIF，原始照片的文件大小不参与判定。

```sh
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgb-dir /your/local/rgb
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --corpus /your/local/heif
```

构建脚本需要下载上游源码。运行测试时无需联网，也不触发 GitHub Actions。临时像素和码流用匿名临时文件传递。若素材有存储限制，请将 `TMPDIR` 设为获准的本地目录。JSON 默认写入被 Git 忽略的 `bench-results/`，包含分辨率、字节数和平台信息，请按本地测量资料保管。

## 未来接入自托管 runner 时的建议

| 位置 | 触发与权限 | 允许处理的内容 |
| --- | --- | --- |
| 代码仓库 | 推送和 PR 使用 GitHub 托管 runner，仓库权限只读 | 代码、合成字节、可公开复现的测试 |
| 独立私有调度仓库 | 仅维护者可写，手动触发，只运行审核过的固定提交 | 固定构建配置、允许披露的汇总值 |
| 专用测试机 | 只向私有调度仓库注册 runner，测试进程使用受限账户 | 仓库外只读素材、临时工作区、本地详细测量记录 |

GitHub 下发任务，自托管 runner 在本机运行测量程序。图片可以预先放在本地磁盘，或从授权的内网存储只读挂载。任务日志和状态仍会回到 GitHub。若合同连汇总结果或联网执行都不允许，改用离线命令并将报告留在本机。

1. 审核待测提交以及依赖和构建脚本。在没有素材访问权的环境中构建固定版本。仅接受经确认的构建产物，不直接运行外部 PR、浮动分支或来自 PR 的缓存。
2. 使用独立的、最小权限的测试进程读取素材。可将测试进程放入无网络的隔离环境。runner 进程保留与 GitHub 通信所需的网络访问。只读挂载能保护文件免遭修改，无法阻止读取或复制。
3. 同一测试机串行处理基准任务。保持 CPU、频率策略、内存限制和线程数一致。每轮清理临时输出，避免下个任务访问前一轮文件。
4. 详细测量保留在本地，禁止将素材目录、转码产物、崩溃转储或完整日志纳入缓存和构建产物。仅按允许字段生成汇总报告，例如路径类别、样本数、库自身耗时、库自身堆峰值和质量结论。不要输出文件名、EXIF、样本哈希和绝对路径。
5. 如需让外部贡献者复现，另做一套可再分发的合成工作负载，独立报告私有数据集和公开数据集的结果。

GitHub 建议避免给公共仓库连接自托管 runner。仓库级注册或组织级访问策略用来限制哪些仓库能调度机器，标签只用于匹配机器。[自托管 runner](https://docs.github.com/en/actions/concepts/runners/self-hosted-runners) · [官方安全建议](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners) · [手动调度](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)
