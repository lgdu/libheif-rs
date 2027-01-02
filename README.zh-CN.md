# libheif-rs

[![CI](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml)
[**下载 v0.3.0**](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0) · [升级指南](docs/upgrading-0.3.md) · [Rust 快速上手](#用-rust-把-heic-转成-avif) · [使用指南](docs/guide/README.md) · [English](README.md)

**用 Rust 读写 HEIC 和 AVIF。** 支持并行解码大图、用增益图还原 HDR 照片和逐帧读写动画。已有的 C 和 C++ 应用可以沿用 libheif 接口。

## 解码性能

用两个逻辑 CPU 解码一张 **4800 万像素的 iPhone HEIC 实拍图**，Linux x86-64 耗时从 573 ms 降到 **196 ms**，ARM64 从 1,423 ms 降到 **352 ms**。两台机器的 RGB8 输出均与原版逐像素一致。

| Rust 接口 · 共 180 组 | 整图解码加速 | 进程峰值内存降幅 | libheif 自身加速 |
|---|---:|---:|---:|
| [HEIC](docs/p204-heic.zh-CN.md) · 54 组 | **2.21–4.51×** | **30.79%–39.45%** | 2.88–6.80× |
| [AVIF](docs/p204-perf.zh-CN.md) · 24 组 | **1.15–1.99×** | **31.73%–57.88%** | 3.33–9.86× |
| [AVIF HDR](docs/p204-hdr.zh-CN.md) · 102 组 | **1.01–3.01×** | **32.15%–52.18%** | 2.20–6.66× |

[Linux 实测数据（5fe32a5）](docs/p20.zh-CN.md)以 libheif 1.23.7 为基线。HEIC 整体收益包含从 libde265 1.1.3 切换到 libde265-rs v0.1.2 的贡献。每组 AVIF 共用同一份 dav1d。HDR 整图耗时包含合成，峰值内存包含输出。

用 v0.2.0 的 Linux 动态库做了 [168 组 C 和 C++ 对照](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0)，整图解码加速 **1.16–3.84×**，进程峰值内存下降 **12.41%–56.06%**，libheif 自身加速 2.10–12.32×。

## C 和 C++ 开发包

每个桌面下载包都含**动态库和静态库**，以及头文件、CMake 和 pkg-config 配置。所有 SDK 在选择 SharpYUV 降采样时都使用内置的 [sharpyuv-rs v0.1.0](https://github.com/lgdu/sharpyuv-rs/releases/tag/v0.1.0)。

| 平台 | 下载 | 安装说明 |
|---|---|---|
| Ubuntu 24.04 | [x86-64](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-linux-x86_64-gnu-sdk.tar.gz) · [ARM64](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-linux-aarch64-gnu-sdk.tar.gz) | [随包提供 libde265-rs](tools/release/README.md) |
| macOS | [Apple Silicon](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-macos-arm64-sdk.tar.gz) | [Homebrew](tools/release/native.md) |
| Windows | [x86-64 MinGW](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-windows-x86_64-gnu-sdk.tar.gz) | [MSYS2 UCRT64](tools/release/native.md) |

用 CMake 链接 `libheif::heif` 或 `libheif::heif_static`。桌面静态库仍需链接外部编解码器。[C 示例](examples/cmake) · [SHA-256 校验值](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/SHA256SUMS)

## Android 和 iOS

[Android AAR](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-android.aar) · [iOS 动态 XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-dynamic.xcframework.zip) · [iOS 静态 XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-static.xcframework.zip)

[Kotlin 源码](tools/release/mobile/android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) · [Swift 源码](tools/release/mobile/ios/HeifReader.swift) · [全部示例](examples/README.zh-CN.md) · [示例 ZIP](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-examples.zip)

两个移动端 SDK 都内置 HEIC 和 AVIF 解码器、AVIF 编码器和 sharpyuv-rs。HEIC 编码需另行提供 x265。[移动端接入指南](tools/release/mobile/README.zh-CN.md) · [校验值](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/SHA256SUMS-mobile)

## 用 Rust 把 HEIC 转成 AVIF

以下示例需要 Rust 1.85 或更高版本。在 Ubuntu 上，进入 Rust 项目目录后运行以下命令。

```sh
sudo apt install build-essential pkg-config libde265-dev libdav1d-dev libaom-dev
cargo add --git https://github.com/lgdu/libheif-rs --tag v0.3.0 \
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
