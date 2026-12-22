# libheif-rs

**Experimental Rust implementation of the HEIF and AVIF container layer.** The first working part reads and writes the ISO BMFF file type box (`ftyp`). Image encoding and decoding are planned. No end-to-end speed or memory results are available yet.

[中文开发计划](docs/roadmap.zh-CN.md) · [性能验收方法](docs/benchmarks.zh-CN.md) · [本地素材与自托管 runner](docs/corpus.zh-CN.md)

This project is independent of the [libheif-rs bindings on crates.io](https://crates.io/crates/libheif-rs). The local crate is called `heif-core`. Publishing is disabled during development. The reference implementation is [strukturag/libheif v1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7).

## Try it

Use Rust 1.85 or later. The current crate builds without native libraries or Cargo dependencies.

```sh
cargo test --workspace --locked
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

## Direction

- Keep container parsing, item references, pixel layout, transforms, scheduling and serialization in Rust. Isolate native codec adapters from the safe core.
- Start with HEIC via libde265 and x265, and AVIF via dav1d and libaom. Version, configuration, output quality and CPU budget must match the reference when comparing implementations.
- Measure **HEIC encode, HEIC decode, AVIF encode and AVIF decode separately**. Each target is at least **2.0× end-to-end speed** and **30% lower peak process RSS** in the same configuration. These are research targets.

## 中文入门

当前可以读写文件头中的格式标识，尚不能生成完整图片或解码像素。先运行上面的测试，再按[路线图](docs/roadmap.zh-CN.md)搭建原版对照程序。仓库内测试使用合成数据，照片和测量日志请保留在仓库外。

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) for local checks and sample handling. The source is licensed under the [GNU Lesser General Public License, version 3 or later](LICENSE) (`LGPL-3.0-or-later`), which incorporates the [GNU GPL v3](COPYING). Native codec libraries and third-party data have their own terms.
