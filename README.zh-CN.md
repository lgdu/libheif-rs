# libheif-rs

[![CI](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml)
[**下载 v0.1.0**](https://github.com/lgdu/libheif-rs/releases/tag/v0.1.0) · [Rust 快速上手](#用-rust-把-heic-转成-avif) · [使用指南](docs/guide/README.md) · [English](README.md)

**用 Rust 读写 HEIC 和 AVIF。** 支持并行解码大图、用增益图还原 HDR 照片和逐帧读写动画。已有的 C 和 C++ 应用可以沿用 libheif 接口。

## HEIC 解码性能

在 [5fe32a5](https://github.com/lgdu/libheif-rs/tree/5fe32a5a3c1ce99c7820a1bd1de6a4e667129949) 上用 Rust 接口和两个逻辑 CPU 解码一张 **4800 万像素的 iPhone 实拍照片**，RGB8 输出与原版逐像素一致。

| Linux 平台 | libheif | libheif-rs | 峰值内存 |
|---|---:|---:|---:|
| 托管 x86-64 | 573 ms | **196 ms** (2.92×) | 228 → **153 MiB** |
| 自持 ARM64 | 1,423 ms | **352 ms** (4.04×) | 228 → **152 MiB** |

与 libheif 1.23.7 + libde265 1.1.3 相比，libheif-rs + libde265-rs 在 [54 组 HEIC 测试](docs/p204-heic.zh-CN.md)中，整图解码加速 **2.21–4.51 倍**，进程峰值内存降低 **30.8%–39.5%**。另见[固定 dav1d 的 AVIF 实测](docs/p204-perf.zh-CN.md)和 [C 和 C++ 客户端实测](docs/p20.zh-CN.md#同一个-c-客户端替换动态库)。

## Linux SDK（C/C++）

**Ubuntu 24.04** · [下载 x86-64](https://github.com/lgdu/libheif-rs/releases/download/v0.1.0/libheif-rs-0.1.0-linux-x86_64-gnu-sdk.tar.gz) · [下载 ARM64](https://github.com/lgdu/libheif-rs/releases/download/v0.1.0/libheif-rs-0.1.0-linux-aarch64-gnu-sdk.tar.gz) · [安装说明与 C 示例](tools/release/README.md)

SDK 默认使用随包的 [libde265-rs](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) 解码 HEIC。将 SDK 完整解压到应用目录，在 SDK 目录内运行 `bash verify-sdk.sh` 即可核对实际加载的解码器。

需要静态库时，[从 main 分支构建](docs/p13-packaging.zh-CN.md)可同时生成 `libheif.so` 和 `libheif.a`。

## 用 Rust 把 HEIC 转成 AVIF

以下示例需要 Rust 1.85 或更高版本。在 Ubuntu 上，进入 Rust 项目目录后运行以下命令。

```sh
sudo apt install build-essential pkg-config libde265-dev libdav1d-dev libaom-dev
cargo add --git https://github.com/lgdu/libheif-rs --tag v0.1.0 \
  heif-heic heif-avif --features heif-avif/encode
```

把以下代码保存为 `src/main.rs`，在项目目录放入 `photo.heic`，运行 `cargo run --release` 即可生成 `photo.avif`。

```rust
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let photo = heif_heic::decode_with_threads(&fs::read("photo.heic")?, 2)?;
    let avif = heif_avif::encode(&photo.rgb, photo.width, photo.height, 80)?;
    fs::write("photo.avif", avif)?;
    Ok(())
}
```

示例使用系统 HEIC 解码器，输出 SDR 静图。要使用与性能测试相同的解码器，请参阅 [Rust 接入 libde265-rs](docs/guide/README.md#use-libde265-rs-with-rust)。

[功能索引](docs/guide/reference.zh-CN.md) · [兼容性矩阵](docs/compatibility.zh-CN.md) · [参与贡献](CONTRIBUTING.md) · [LGPL-3.0-or-later](LICENSE)
