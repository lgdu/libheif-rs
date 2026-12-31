# libheif-rs guide

[Project home](../../README.md) · [中文首页](../../README.zh-CN.md) · [中文功能索引](reference.zh-CN.md)

| I want to… | Start here |
|---|---|
| Use an existing C or C++ application | [Linux SDK and sample client](../../tools/release/README.md) · [macOS and Windows SDKs](../../tools/release/native.md) |
| Convert a photo with Rust | [HEIC to AVIF](../../README.md#convert-heic-to-avif-in-rust) |
| Read or write still images | [Decoding](images.md) · [HEIC encoding](images.md#encode-a-heic-image) · [AVIF encoding](images.md#encode-an-avif-image) |
| Work with large or transparent photos | [Tiles](images.md#grids-and-overlays) · [Alpha](images.md#choosing-rgba-precision) · [HDR gain maps](hdr.md) |
| Edit image collections | [Thumbnails and depth](images.md#collections-thumbnails-alpha-and-depth) · [Metadata](images.md#image-and-sample-metadata) |
| Play, seek or encode animations | [HEIC and AVIF sequences](animation.md) |
| Evaluate the library | [Supported features](compatibility.md) · [Benchmarks](performance.md) · [Current feature audit](../feature-audit.zh-CN.md) · [0.3.0 migration](../upgrading-0.3.md) |

## Use libde265-rs with Rust

The [Linux SDK](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0) loads libde265-rs by default for C and C++. Cargo uses the decoder found by `pkg-config`. To use the same HEIC decoder as the SDK in a Rust application, run the following from your application directory in a new shell. Point `sdk` at the extracted directory for your machine.

```sh
sdk=/absolute/path/to/libheif-rs-0.2.0-linux-$(uname -m)-gnu-sdk
export PKG_CONFIG_PATH="$sdk/libde265-rs/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$sdk/libde265-rs/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
cargo run --release
```

Keep the loader path in the process environment when running the application. Both HEIC decoders report the same ABI version. For a project named `photo-demo`, run `ldd target/release/photo-demo | grep libde265` to confirm which decoder the application loads.

## Explore the source

Run the following commands from the root of a [libheif-rs checkout](https://github.com/lgdu/libheif-rs). The Rust crates use Git or path dependencies. The similarly named [crates.io package](https://crates.io/crates/libheif-rs) is a separate project.

Use Rust 1.85 or later. The default workspace member `heif-core` needs no native libraries or external Cargo dependencies.
The optional `heif-core/compression` feature adds `miniz_oxide` and `brotli` for masks and captions.

```sh
cargo test --locked -p heif-core
cargo run --locked --example inspect -- /path/to/photo.heic
```

```rust
use heif_core::FileType;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let brands = [*b"avif", *b"mif1"];
    let header = FileType::new(*b"avif", 0, &brands)?;
    let mut bytes = Vec::new();
    header.write_to(&mut bytes)?;
    let parsed = FileType::parse(&bytes)?;
    assert_eq!(parsed.major_brand, *b"avif");
    Ok(())
}
```

The parser expects a leading `ftyp` box, borrows the compatible brand list and accepts at most 1,024 entries. The writer outputs a single box. A brand alone cannot tell you whether a file contains a valid, decodable image.

## Install the Linux library and tools

Use a private prefix to keep the project's `libheif.so.1` separate from the
system library. The [Linux packaging guide](../p13-packaging.zh-CN.md)
lists dependencies, offline inputs and plugin paths. CMake 3.21+ builds the
Rust provider and uses the pinned libheif 1.23.7 sources for headers, C++
command-line tools and loadable codec modules.

```sh
prefix="$PWD/target/install/release"
cmake --preset release -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib
cmake --build --preset release --parallel 4
cmake --install target/cmake/release
"$prefix/bin/heif-info" --version
"$prefix/bin/heif-dec" --list-decoders
```

Both v0.2.0 Linux SDKs and the default source build provide `libheif.so.1`
and `libheif.a`. Set `prefix` to the unpacked SDK or install directory and
select one library for each executable.

```sh
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
cc app.c $(pkg-config --cflags --libs libheif) -Wl,-rpath,"$prefix/lib" -o app
cc app.c $(pkg-config --cflags --libs libheif-static) -o app-static
```

With CMake, set `CMAKE_PREFIX_PATH` to the install prefix and use
`find_package(libheif 1.23.7 CONFIG REQUIRED)`. Link to `libheif::heif`
or `libheif::heif_static`. The latter includes the Rust core and sharpyuv-rs.
Install development packages for the external codecs too. To omit the
archive, set `-DBUILD_STATIC_LIBS=OFF`. For an archive alone, configure a
fresh build with `-DBUILD_SHARED_LIBS=OFF` and leave tools and plugin loading
disabled. `cargo build --release --locked -p heif-capi` generates both forms
without installing headers or package metadata. For manual linking, get
the native libraries with `cargo rustc --release --locked -p heif-capi --lib -- --print native-static-libs`.

The [Linux SDK example](../../examples/cmake) builds the same C source twice.
CTest checks the paths of the loaded libraries and compares the RGBA8 output
for HEIC and AVIF.

`release` installs five modules and scans trusted plugin directories on startup.
Use `release-noplugins` to disable dynamic loading. `develop` adds the Bayer
generator and metadata options. Both `develop` and `testing` support CTest.
`fuzzing` builds the static library only. [Command comparisons](../p13-commands.csv)
cover HEIC and AVIF cross-reads, codec listings, thumbnails, metadata and Bayer
planes. The [option inventory](../compatibility/cli.csv) distinguishes parser
checks from complete operations. [Installed CLI checks](../p13-cli-public.csv)
compare 357 `heif-info` reports and the native planes of 351 primary image IDs
on each architecture. Both libraries return identical plane bytes for 350 images.
For `quebec_3layer_op2.avif`, the original `heif-test` exits successfully with
empty output. The Rust library produces 98,280 bytes.

## Contributing and license

See [CONTRIBUTING.md](../../CONTRIBUTING.md) for local checks and sample handling. The source is licensed under the [GNU Lesser General Public License, version 3 or later](../../LICENSE) (`LGPL-3.0-or-later`), which incorporates the [GNU GPL v3](../../COPYING). Native codec libraries and third-party data have their own terms. The optional HEIC encoder links to x265. Review the [x265 license](https://www.videolan.org/developers/x265.html) and applicable HEVC patent requirements before distributing binaries.
