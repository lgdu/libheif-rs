# libheif-rs

[![CI](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml)
[**Download v0.3.0**](https://github.com/lgdu/libheif-rs/releases/tag/v0.3.0) · [Upgrade guide](docs/upgrading-0.3.md) · [Rust quick start](#convert-heic-to-avif-in-rust) · [Guide](docs/guide/README.md) · [简体中文](README.zh-CN.md)

**Read and write HEIC and AVIF in Rust.** Decode large photos in parallel, render HDR photos from gain maps, or step through animations. C and C++ apps can keep using the libheif API.

## Decode performance

A **48 MP iPhone HEIC** decoded in **196 ms** on Linux x86-64 (down from 573 ms) and **352 ms** on ARM64 (down from 1,423 ms). Both runs used two logical CPUs and matched libheif's RGB8 output pixel for pixel.

| Rust API · 180 comparisons | Full decode speedup | Lower peak memory | Speedup outside the codec |
|---|---:|---:|---:|
| [HEIC](docs/guide/performance.md#heic-decode-performance) · 54 | **2.21–4.51×** | **30.79–39.45%** | 2.88–6.80× |
| [AVIF](docs/guide/performance.md#avif-decode-performance-at-p204) · 24 | **1.15–1.99×** | **31.73–57.88%** | 3.33–9.86× |
| [AVIF HDR](docs/guide/performance.md#avif-hdr) · 102 | **1.01–3.01×** | **32.15–52.18%** | 2.20–6.66× |

[Linux benchmarks at 5fe32a5](docs/guide/performance.md) compare against libheif 1.23.7. HEIC includes switching from libde265 1.1.3 to libde265-rs v0.1.2. Each AVIF pair uses the same dav1d. Full HDR decode includes composition. Peak RSS includes the output.

In [168 C and C++ comparisons](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0) using the v0.2.0 Linux shared libraries, full decode was **1.16–3.84×** faster and peak RSS fell **12.41–56.06%**. Work outside the codec was 2.10–12.32× faster.

## C and C++ SDKs

Each desktop download includes **shared and static libraries**, headers, CMake targets and pkg-config files. All SDKs use the bundled [sharpyuv-rs v0.1.0](https://github.com/lgdu/sharpyuv-rs/releases/tag/v0.1.0) when you select SharpYUV downsampling.

| Platform | Download | Setup |
|---|---|---|
| Ubuntu 24.04 | [x86-64](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-linux-x86_64-gnu-sdk.tar.gz) · [ARM64](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-linux-aarch64-gnu-sdk.tar.gz) | [Bundled libde265-rs](tools/release/README.md) |
| macOS | [Apple Silicon](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-macos-arm64-sdk.tar.gz) | [Homebrew](tools/release/native.md) |
| Windows | [x86-64 MinGW](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-windows-x86_64-gnu-sdk.tar.gz) | [MSYS2 UCRT64](tools/release/native.md) |

Link `libheif::heif` or `libheif::heif_static` with CMake. Desktop static clients still need the codec libraries. [C example](examples/cmake) · [SHA-256 checksums](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/SHA256SUMS)

## Android and iOS

[Android AAR](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-android.aar) · [iOS dynamic XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-dynamic.xcframework.zip) · [iOS static XCFramework](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-ios-static.xcframework.zip)

[Kotlin source](tools/release/mobile/android/example/src/main/java/io/github/lgdu/heif/example/MainActivity.kt) · [Swift source](tools/release/mobile/ios/HeifReader.swift) · [All examples](examples/README.md) · [Examples ZIP](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/libheif-rs-0.3.0-mobile-examples.zip)

Both SDKs include HEIC and AVIF decoders, AVIF encoding and sharpyuv-rs. HEIC encoding requires a separate x265 provider. [Mobile setup](tools/release/mobile/README.md) · [Checksums](https://github.com/lgdu/libheif-rs/releases/download/v0.3.0/SHA256SUMS-mobile)

## Convert HEIC to AVIF in Rust

In a Rust 1.85+ project on Ubuntu, install the codecs and add both crates.

```sh
sudo apt install build-essential pkg-config libde265-dev libdav1d-dev libaom-dev
cargo add --git https://github.com/lgdu/libheif-rs --tag v0.3.0 \
  heif-heic heif-avif --features heif-avif/encode
```

Save this as `src/main.rs` and run `cargo run --release` with `photo.heic` in the project directory.

```rust
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let photo = heif_heic::decode_with_threads(&fs::read("photo.heic")?, 2)?;
    let avif = heif_avif::encode(&photo.rgb, photo.width, photo.height, 80)?;
    fs::write("photo.avif", avif)?;
    Ok(())
}
```

This example uses the system HEIC decoder and writes an SDR still. To match the benchmark setup, [use libde265-rs with Rust](docs/guide/README.md#use-libde265-rs-with-rust).

[More examples](docs/guide/README.md) · [Compatibility](docs/guide/compatibility.md) · [Contributing](CONTRIBUTING.md) · [LGPL-3.0-or-later](LICENSE)
