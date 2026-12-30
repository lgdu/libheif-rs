# libheif-rs

[![CI](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml)
[**Download v0.1.0**](https://github.com/lgdu/libheif-rs/releases/tag/v0.1.0) · [Rust quick start](#convert-heic-to-avif-in-rust) · [Guide](docs/guide/README.md) · [简体中文](README.zh-CN.md)

**Read and write HEIC and AVIF in Rust.** Decode large photos in parallel, render HDR photos from gain maps, or step through animations. C and C++ apps can keep using the libheif API.

## HEIC decode performance

Using two logical CPUs, the Rust API at [5fe32a5](https://github.com/lgdu/libheif-rs/tree/5fe32a5a3c1ce99c7820a1bd1de6a4e667129949) decoded a **48 MP iPhone photo**. Its RGB8 output matched libheif pixel for pixel.

| Linux | libheif | libheif-rs | Peak memory |
|---|---:|---:|---:|
| x86-64 · hosted | 573 ms | **196 ms** (2.92×) | 228 → **153 MiB** |
| ARM64 · self-hosted | 1,423 ms | **352 ms** (4.04×) | 228 → **152 MiB** |

Across [54 HEIC comparisons](docs/guide/performance.md#heic-decode-performance), libheif-rs with libde265-rs decoded images **2.21–4.51× as fast** as libheif 1.23.7 with libde265 1.1.3 and used **30.8–39.5% less peak memory**. See also [AVIF with the same dav1d](docs/guide/performance.md#avif-decode-performance-at-p204) and [C and C++ with the Linux SDK](docs/guide/performance.md#linux-shared-library).

## Linux SDK for C and C++

**Ubuntu 24.04** · [x86-64](https://github.com/lgdu/libheif-rs/releases/download/v0.1.0/libheif-rs-0.1.0-linux-x86_64-gnu-sdk.tar.gz) · [ARM64](https://github.com/lgdu/libheif-rs/releases/download/v0.1.0/libheif-rs-0.1.0-linux-aarch64-gnu-sdk.tar.gz) · [Setup and C example](tools/release/README.md)

The SDK bundles [libde265-rs](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2) as the default HEIC decoder. Unpack it alongside your application and run `bash verify-sdk.sh` inside the SDK directory.

Need a static library? [Build from main](docs/guide/README.md#install-the-linux-library-and-tools) to get both `libheif.so` and `libheif.a`.

## Convert HEIC to AVIF in Rust

In a Rust 1.85+ project on Ubuntu, install the codecs and add both crates.

```sh
sudo apt install build-essential pkg-config libde265-dev libdav1d-dev libaom-dev
cargo add --git https://github.com/lgdu/libheif-rs --tag v0.1.0 \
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
