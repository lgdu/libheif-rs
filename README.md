# libheif-rs

**Experimental Rust HEIF container parser and AVIF still-image decoder.** `heif-core` resolves the coded primary item. `heif-avif` decodes opaque 8-bit 4:2:0 AVIF into RGB8 using dav1d and Rust color conversion. HEIC decoding and both encoders are still planned.

[中文开发计划](docs/roadmap.zh-CN.md) · [性能验收方法](docs/benchmarks.zh-CN.md) · [本地素材与自托管 runner](docs/corpus.zh-CN.md)

This project is independent of the [libheif-rs bindings on crates.io](https://crates.io/crates/libheif-rs). Both local crates have publishing disabled during development. The reference implementation is [strukturag/libheif v1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7).

## Try it

Use Rust 1.85 or later. The default workspace member `heif-core` needs no native libraries or external Cargo dependencies.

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

## Decode an AVIF

On Linux with a C compiler, pkg-config and dav1d development headers, the decoder links directly to dav1d. The upstream libheif build is only needed for the comparison below.

```sh
sudo apt-get install -y build-essential pkg-config libdav1d-dev
cargo test --workspace --locked
cargo run --release --locked -p heif-avif --example decode -- /path/to/photo.avif > image.ppm
```

```rust
let file = std::fs::read("photo.avif")?;
let item = heif_core::PrimaryItem::parse(&file)?;
let image = heif_avif::decode(&file)?;
assert_eq!((item.width, item.height), (image.width, image.height));
assert_eq!(image.rgb.len(), image.width as usize * image.height as usize * 3);
```

The first decoder accepts a single coded primary picture without auxiliary images, grid composition or geometric transforms. Full- and limited-range RGB conversion use AVX2 when available on x86-64 and scalar code elsewhere. See [supported features and paired measurements](docs/avif-decode.zh-CN.md).

## Benchmark upstream libheif on Linux

From the repository root on Ubuntu 24.04, build the pinned release and run a quick check with a generated RGB image.

```sh
sudo apt-get install -y build-essential cmake pkg-config curl python3 \
  libx265-dev libde265-dev libaom-dev libdav1d-dev
benchmarks/libheif/build.sh
python3 benchmarks/libheif/run.py --synthetic 320x240 --warmup 0 --runs 1
```

For a local directory containing both HEIC and AVIF files, run `python3 benchmarks/libheif/run.py --corpus /path/to/images`. Use `--case heic-decode` for a single operation. The first benchmark covers opaque 8-bit primary images. By default, each operation reports libheif self time and the peak of its own live heap allocations. Native codec execution and private memory are excluded. Timing and heap accounting use separate processes. Results stay in `bench-results/`. CI uses generated images only. See the [benchmark guide](docs/benchmarks.zh-CN.md) for RGB inputs, measurement boundaries and the JSON fields.

For paired AVIF decode, build the Rust worker and run with `--compare-rust`. The controller checks RGB8, I420 planes and color descriptions before measuring both implementations on the same compressed input.

```sh
cargo build --release --locked -p heif-avif --features bench --example avif-worker
python3 benchmarks/libheif/run.py --compare-rust --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --corpus /path/to/avif
```

Use `--end-to-end` for a wall-time and RSS diagnostic, or `--compare-codecs` for a [direct codec comparison](docs/codecs.zh-CN.md). Neither diagnostic sets performance targets.

## Direction

- Keep container parsing, item references, pixel layout, transforms, scheduling and serialization in Rust. Isolate native codec adapters from the safe core.
- Start with HEIC via libde265 and x265, and AVIF via dav1d and libaom. Version, configuration, output quality and CPU budget must match the reference when comparing implementations.
- Measure **HEIC encode, HEIC decode, AVIF encode and AVIF decode separately**. For each operation, aim for **at least 2.0× faster library code** and **at least 30% lower peak live heap usage by the library**, with identical backends, settings and output requirements. These are research targets.

## 中文入门

Rust 已实现 HEIF 主图定位、连续码流借用、分段数据拼接，以及静态 AVIF 解码。详见 [AVIF 解码实测与本地复现](docs/avif-decode.zh-CN.md)。原版 libheif 的四项[核心基准](docs/core-baseline.zh-CN.md)仍可独立运行。性能目标只覆盖库自身的代码和堆内存。真实图片和测量日志请勿提交。

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) for local checks and sample handling. The source is licensed under the [GNU Lesser General Public License, version 3 or later](LICENSE) (`LGPL-3.0-or-later`), which incorporates the [GNU GPL v3](COPYING). Native codec libraries and third-party data have their own terms.
