# libheif-rs

[![CI](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/lgdu/libheif-rs/actions/workflows/ci.yml)
[Quick start](#try-it) · [C API](docs/c-api.zh-CN.md) · [HEIC performance](#heic-decode-performance) · [Decoding](#decode-a-heic-or-avif-image) · [Encoding](#encode-a-heic-image) · [中文入门](#中文入门)

**A Rust implementation of HEIF for HEIC, AVIF, JPEG, JPEG 2000, HTJ2K, AVC, VVC and uncompressed images.** Read and write still images
and animation tracks, assemble tiled photos and render HDR gain maps. Rust handles
the container, tile scheduling and pixel transforms. Codec libraries handle the bitstreams.

Experimental · Rust 1.85+ · [LGPL-3.0-or-later](LICENSE) · [Compatibility matrix](docs/compatibility.zh-CN.md)

**[Download v0.1.0 for Linux](https://github.com/lgdu/libheif-rs/releases/tag/v0.1.0)** · x86-64 and ARM64 · Ubuntu 24.04
C/C++ SDKs include **[libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)** as the default HEIC decoder.
Extract the whole directory and run `bash verify-sdk.sh` inside it to check the loaded library.
The decoder ID remains `libde265`. [Dependencies, example and rebuild instructions](tools/release/README.md).
Direct Cargo and CMake builds still use the libde265 provider selected by pkg-config.

[P18 acceptance](docs/p18.zh-CN.md) · [Color conversion](docs/p181-color.zh-CN.md) · [Grid writing](docs/p182-grid.zh-CN.md) · [Offline SDK builds](docs/p183-distribution.zh-CN.md) · [Browser playback](docs/p184-web.zh-CN.md) · [Remaining coverage](docs/p18/gaps.csv)

[P17 acceptance](docs/p17.zh-CN.md) · [SDK and external plugins](docs/p171-distribution.zh-CN.md) · [Tiled alpha and pyramid groups](docs/p172-images.zh-CN.md) · [Upstream branches](docs/p173-ports.zh-CN.md) · [Browser playback and ICC](docs/p174-web.zh-CN.md)

[P16 acceptance](docs/p16.zh-CN.md) · [ImageMagick and libvips](docs/p161.zh-CN.md) · [Layers and pyramids](docs/p162-layers.zh-CN.md) · [Tiled HDR](docs/p162-gain.zh-CN.md) · [Browser HEIC stills and animation](docs/p163-web.zh-CN.md)

[Bounded window decoding](docs/p141e.zh-CN.md) · [Independent playback and audio preroll](docs/p141-fragments.zh-CN.md) · [Capture metadata and image coordinates](docs/p141-capture.zh-CN.md)

[Fragmented sequences and audio](docs/p141.zh-CN.md) · [Read packets incrementally or cut at common visual sync points](docs/p141c.zh-CN.md). [Bound compressed input with `FragmentWindow` or encode separate Alpha tracks with external plugins](docs/p141d.zh-CN.md). Mux PCM or pre-encoded audio. Export a flat movie for libheif 1.23.7 readers.

## HEIC decode performance

We measured the time to decode HEIC and AVIF files from memory to complete RGB8 primary images on two self-hosted
Linux machines. The HEIC baseline is **[libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7) + [libde265 1.1.3](https://github.com/strukturag/libde265/releases/tag/v1.1.3)**.

### P18 results at [a7ed536](https://github.com/lgdu/libheif-rs/tree/a7ed5365054ffe8af2c448f411e3424ba3d4e781)

With [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2),
**36/36 HEIC comparisons** reached both 2× speed and 30% lower process peak RSS.
The 24 MP and 48 MP phone photos met both targets in 8/8 comparisons.
On two x86-64 CPUs the 1024² checkerboard used 8,984 KiB compared with
12,984 KiB upstream, a 30.81% reduction and a 3.79× speedup.

The HEIC gains include the decoder change. Keeping libde265 1.1.3 on both
sides reached both targets in **0/36** cases. With dav1d 1.0.0 on both
sides, AVIF met the speed target in **1/16** cases and the memory target
in **16/16**. On one CPU, dav1d accounted for 79.3–93.5% of Rust wall time.

Each cell shows **speedup · peak RSS reduction** using geometric means of
per-file ratios. We scored each file, host and CPU budget separately.
Eight HEIC grids and four AVIF files ran on one and two CPUs. Two untiled
HEIC files ran on one CPU only.

| Format | Host | One CPU | Two CPUs | Both targets |
|---|---|---:|---:|---:|
| HEIC | ARM64 | 3.205× · 35.66% | 3.535× · 35.04% | 18/18 |
| HEIC | x86-64 | 2.867× · 33.20% | 3.534× · 32.78% | 18/18 |
| HEIC, same decoder | ARM64 | 1.255× · 28.74% | 1.389× · 29.92% | 0/18 |
| HEIC, same decoder | x86-64 | 1.441× · 27.15% | 1.694× · 29.20% | 0/18 |
| AVIF | ARM64 | 1.311× · 41.30% | 1.538× · 50.90% | 0/8 |
| AVIF | x86-64 | 1.479× · 37.40% | 1.704× · 47.00% | 1/8 |

Time covers parsing, decoding and producing the full RGB8 image from memory.
Peak RSS includes input, decoder, temporary storage and output. We used the
median time and highest RSS of twelve independent processes after two warmups.
The P18 comparison used separate builds for the two HEIC decoders. The
v0.1.0 Linux SDK defaults to the libde265-rs version measured here.
It requires Ubuntu 24.04 codec ABIs, including `libx265.so.199`. Check
`NEEDED` before loading the library. The packages use libaom 3.8.2 headers, so
[`auto-tiles`](docs/p161.zh-CN.md#最终开发包与-av1-瓦片) has no effect on the AV1 bitstream.

[Per-file results](docs/p18/decode.csv) · [Raw trials](docs/p18/trials.csv)
· [AVIF stages](docs/p18/stages.csv) · [Two-CPU profiles](docs/p18/parallel.csv)
· [P18 report](docs/p18.zh-CN.md) · [Previous results](docs/p17.zh-CN.md)

[Same-decoder grid scaling](docs/p18/native-paths.csv) · [Grid worker timings](docs/p18/grid-stages.csv) · [Sequence latency](docs/p18/latency.csv) · [SDK dependency lock and decoder selection](docs/p171-distribution.zh-CN.md)

### Earlier HEIC comparison at 5e09f76

<!-- heic-highlight:start -->
**Six tiled images, two CPUs** · libheif-rs + [libde265-rs v0.1.2](https://github.com/lgdu/libde265-rs/releases/tag/v0.1.2)

- **ARM64** · 3.50× as fast, 35.1% lower peak RSS
- **x86-64** · 3.43× as fast, 32.4% lower peak RSS
<!-- heic-highlight:end -->

The chart shows the two iPhone photos in that group. The middle bar keeps
libde265 to isolate the effect of switching to libheif-rs.

<picture>
  <source media="(max-width: 660px) and (prefers-color-scheme: dark)" srcset="benchmarks/heic-public/rgb8-mobile-dark.svg">
  <source media="(max-width: 660px)" srcset="benchmarks/heic-public/rgb8-mobile.svg">
  <source media="(prefers-color-scheme: dark)" srcset="benchmarks/heic-public/rgb8-dark.svg">
  <img src="benchmarks/heic-public/rgb8.svg" width="100%" alt="Median time and peak RSS for all three builds on 24 MP and 48 MP iPhone photos with two CPUs. See the linked per-file results for values.">
</picture>

Each cell shows **speedup · change in peak RSS** against the same host's baseline.
Above 1× is faster. Below 1× is slower. Negative percentages mean less memory.

<!-- heic-rgb8:start -->
| Linux host | CPUs | Inputs | libheif-rs + libde265 | libheif-rs + libde265-rs |
|---|---:|---|---:|---:|
| ARM64 | 1 | 2 single images | 1.58× · −18.4% | **2.91× · −39.1%** |
| ARM64 | 1 | 6 grids | 1.22× · −30.3% | **3.27× · −35.4%** |
| ARM64 | 2 | 6 grids | 1.44× · −29.6% | **3.50× · −35.1%** |
| x86-64 | 1 | 2 single images | 1.88× · −16.5% | **2.55× · −32.5%** |
| x86-64 | 1 | 6 grids | 1.39× · −29.2% | **2.99× · −33.5%** |
| x86-64 | 2 | 6 grids | 1.71× · −27.7% | **3.43× · −32.4%** |

With libde265-rs, we met both targets (at least 2× speedup and 30% lower peak RSS)
in **14 of 14 cases** on ARM64 and **13 of 14 cases** on x86-64. Each file counts once per CPU budget.
<!-- heic-rgb8:end -->

We tested six tiled images on one and two logical CPUs and two untiled images on one
CPU. All three builds produced identical RGB8 pixels. Each group shows geometric means
of per-file ratios, using median time and the highest whole-process RSS from 12 runs.
RSS includes the input, decoder and output. These numbers cover the SDR primary image only.

[Per-file results and reproduction steps](benchmarks/heic-public/README.md) · [x86-64 time breakdown](benchmarks/heic-public/README.md#where-does-the-time-go-on-x86-64) · [Measured values](benchmarks/heic-public/rgb8.csv) · [106-file correctness suite](docs/heic-public.zh-CN.md)

## Project status

- `heif-core` indexes still images and animation tracks and edits mixed-layout collections, thumbnails, alpha and depth references.
- `heif-heic` uses the libde265 ABI and `heif-avif` uses dav1d. Through `heif-pixels`, both decode 8-, 10- and 12-bit monochrome, 4:2:0, 4:2:2 and 4:4:4 images to RGB8, wide RGB(A) or native planes, including images with alpha.
- [`heif-jpeg`](docs/jpeg.zh-CN.md) reads and writes JPEG items and Motion JPEG tracks with libjpeg-turbo. Enable `ffmpeg` for optional MJPEG decoding and `heif-sequence/jpeg` for playback across HEVC and JPEG descriptions.
- [`heif-j2k`](docs/jpeg2000.zh-CN.md) handles JPEG 2000 and HTJ2K items and tracks. OpenJPEG is the default decoder. Enable `openjph` for HT encoding, `ffmpeg` for software decoding and `heif-sequence/j2k` for playback. Reversible HT output from FFmpeg is checked against OpenJPEG before delivery.
- [`heif-avc`](docs/avc.zh-CN.md) reads AVC stills and tracks. OpenH264 is enabled by default for 8-bit grey and 4:2:0. Enable `ffmpeg` for 10-bit, other chroma formats and verification of reordered OpenH264 frames. Enable `x264` for encoding and `heif-sequence/avc` for mixed tracks.
- [`heif-vvc`](docs/vvc.zh-CN.md) reads VVC (H.266) items and tracks with `vvdec` or `ffmpeg`. Choose `vvenc` or `uvg266` for encoding. Each backend is opt-in. For mixed tracks enable `heif-sequence/vvdec` or both `heif-sequence/vvc` and `heif-sequence/ffmpeg`.
- [`heif_core::uncompressed`](docs/uncompressed.zh-CN.md) reads and writes `unci` images and `uncv` tracks. Native planes retain mixed precision and repeated channels. The optional `heif-core/compression` feature adds Deflate, zlib and Brotli for still images.
- The optional `encode` feature enables x265 for HEIC and libaom for AVIF. [Additional planar encoders](#choose-a-planar-encoder) include Kvazaar, rav1e and SVT-AV1.

This project is independent of the [libheif-rs bindings on crates.io](https://crates.io/crates/libheif-rs).
The crates are unpublished and implement a subset of the upstream behavior.
On Linux x86-64 and ARM64, [`heif-capi`](docs/c-api.zh-CN.md) exports all 466 public symbols
of the libheif 1.23.7 reference build. [Behavioral coverage](docs/compatibility/api.csv)
is scoped per function for all 466. The [final Linux review](docs/p13-final.zh-CN.md) adds
[209 C and C++ comparisons](docs/p13-final-review.csv) to the preceding 257.
In the [P18 upstream comparison](docs/p18.zh-CN.md), the same test programs
passed [303/303 active cases](docs/p15/cases.csv) with each provider, including
25 cases run with optional plugins. Another 243 cases depend on internal C++
classes and have separate Rust tests. Upstream disables two cases.
[All 546 active cases](docs/p162-ports.zh-CN.md) have named Rust tests.
The [branch review](docs/p181-color.zh-CN.md) now covers all 210 branches. The color
probe supports every successful upstream state pair, with some rounding differences. The PNG, TIFF and Exif fixture readers now
run independently of the upstream import tools. One test uses the C++ wrapper.
[ImageMagick and libvips](docs/p161.zh-CN.md) each read every file that worked with upstream
in a panel of 357 public inputs, with matching output bytes.
The four [experimental image functions](docs/p162-layers.zh-CN.md) require an opt-in build.
[Known gaps](docs/p13-outstanding.csv) include optional builds and tools.
Use an isolated library path for evaluation.
The [P13 native checks](docs/release.zh-CN.md)
cover both Linux targets and an opt-in `plugin-discovery` build. C clients can read HEIC
and AVIF files, memory buffers or [callback streams](docs/c-stream.csv). Outputs include native YUV and monochrome
planes with 8, 10 or 12 significant bits, RGB8/RGBA8, and big- or little-endian
RGB(A) words. The [357-file comparison](docs/c-planes.csv) uses one C binary
with both libraries and checks visible rows separately for each channel.
The same clients check [resource limits](docs/c-limits.csv), [warnings](docs/c-warnings.csv),
[Grid progress and cancellation](docs/c-progress.csv) and [decode options](docs/c-options.csv).
[C and C++ clients](docs/c-catalog.csv) built with the upstream headers also
check thumbnails, auxiliary and depth images, Grid tiles, ICC/NCLX, properties
and metadata. The [ISO gain map tests](docs/c-gain-cases.csv) follow the
`tmap` references and decode both inputs independently.
The [encoding tests](docs/c-encode.csv) use the same C and C++ clients to create
and fill images, select x265 or libaom, set parameters and write HEIC or AVIF
to files and callbacks. Both libraries read each other's output. An additional
[quality and size comparison](docs/c-encode-public.csv) uses eight public images.
[32 cross-read cases](docs/c-author.csv) cover thumbnails, auxiliary and depth
images, Exif, XMP, generic metadata and item properties. In two cases the Rust
writer preserves a URI type omitted by libheif 1.23.7.
[Derived image tests](docs/c-derived.csv) cover whole and incremental grids,
overlays with grid and identity inputs, and ISO and Apple gain maps.
[Region tests](docs/c-areas.csv) cover cropping and extracting areas across
14 pixel layouts. [Display and brand tests](docs/c-display.csv) check static HDR
properties, pixel aspect ratios and file brands on HEIC and AVIF output.
[Sequence tests](docs/c-sequences.csv) cover HEIC and AVIF tracks, repeats, timestamps and
metadata. All [119 public animation frames](docs/c-sequences-public.csv) match the reference
in duration and visible YUV bytes. The [plugin test](docs/c-plugins.csv) loads the original
libaom encoder and decoder. [Go](bindings/go/check.sh) and [Node](bindings/node/check.sh)
clients exercise both providers. Browser WebAssembly remains untested.

Build the shared library with the x265 and libaom development packages alongside
dav1d and libde265. Memory budgets cover a subset of allocations. Keep the
experimental library in a separate directory. The [compatibility inventory](docs/compatibility.zh-CN.md) tracks
implementation and verification separately for each upstream declaration, behavior,
option, codec combination and test case. [Generate a searchable offline view](CONTRIBUTING.md#compatibility-inventory).

[功能兼容性矩阵](docs/compatibility.zh-CN.md) · [中文开发计划](docs/roadmap.zh-CN.md) · [性能验收方法](docs/benchmarks.zh-CN.md) · [本地素材与自托管 runner](docs/corpus.zh-CN.md)

## Install the Linux library and tools

Use a private prefix to keep the experimental `libheif.so.1` separate from the
system library. The [Linux packaging guide](docs/p13-packaging.zh-CN.md)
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

`release` installs five modules and scans trusted plugin directories on startup.
Use `release-noplugins` to disable dynamic loading. `develop` adds the Bayer
generator and metadata options. Both `develop` and `testing` support CTest.
`fuzzing` builds the static library only. [Command comparisons](docs/p13-commands.csv)
cover HEIC and AVIF cross-reads, codec listings, thumbnails, metadata and Bayer
planes. The [option inventory](docs/compatibility/cli.csv) distinguishes parser
checks from complete operations. [Installed CLI checks](docs/p13-cli-public.csv)
compare 357 `heif-info` reports and the native planes of 351 primary image IDs
on each architecture. Both libraries return identical plane bytes for 350 images.
For `quebec_3layer_op2.avif`, the original `heif-test` exits successfully with
empty output. The Rust library produces 98,280 bytes.

## Try it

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

## Decode a HEIC or AVIF image

The default decoders are libde265 for HEIC and dav1d for AVIF. Enable `libaom-decoder` for AVIF or `ffmpeg` for either format to [select another decoder](docs/decoder-backends.zh-CN.md). Install `libaom-dev` or `libavcodec-dev libavutil-dev` for the corresponding feature. `available_decoders()` reports the registered implementations. Explicit selections never fall back. The FFmpeg AV1 decoder in our Linux build uses libdav1d.

```rust
use heif_avif::{DecoderBackend, decode_planar_with_backend};

fn load(data: &[u8]) -> Result<heif_avif::PlanarImage, heif_avif::DecodeError> {
    decode_planar_with_backend(data, 4, DecoderBackend::Libaom)
}
```

The optional backends support opaque stills and animation tracks including Alpha and depth. For standalone transparent images, HDR composition or AV1 spatial layer selection, use the existing specialized APIs. [Plugin comparisons](docs/decoder-interop.csv) cover 114 cases including delayed output, looping and sample description changes. [Public track tests](docs/decoder-tracks.csv) compare 46 playback runs to the defaults.

The Linux decoders link directly to their respective native libraries. The Rust decoders run without the original libheif shared library. Use Rust 1.85 or later and libde265 1.x from 1.0.7 onwards for HEIC.

```sh
sudo apt-get install -y build-essential pkg-config libde265-dev libdav1d-dev libjpeg-dev libopenjp2-7-dev libopenh264-dev libx265-dev libaom-dev
cargo test --workspace --locked
cargo run --release --locked -p heif-heic --example decode-heic -- /path/to/photo.heic > heic.ppm
cargo run --release --locked -p heif-avif --example decode -- /path/to/photo.avif > avif.ppm
```

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.heic")?;
    let image = heif_heic::decode(&file)?;
    assert_eq!(image.rgb.len(), image.width as usize * image.height as usize * 3);
    Ok(())
}
```

Both decoders support single-level grids in [HEIC](docs/heic-grid.zh-CN.md) and [AVIF](docs/avif-gain.zh-CN.md). For RGB8, call `decode`, `decode_with_threads` or `decode_item` with the primary ID. Inspect the layout with `heif_core::Grid::parse(&file)`. Use `heif_heic::decode_with_threads(&file, 4)` to request up to four independent tiles at a time. The decoder clips partial edge tiles and applies primary grid rotation and mirroring in association order. Use `decode_wide_with_threads` for packed RGB or RGBA words and `grid_format` to check the sample format across tiles. For HEIC and AVIF, `decode_rgba` and `decode_wide_rgba` also support an independently tiled alpha plane or one alpha item per colour tile. Grid and child apertures, rotations and mirrors are applied in property order. Nested grids remain unsupported.

For [nested grids and identity images](docs/grid-derived.zh-CN.md), both codecs
support opaque graphs through the regular `decode`, `decode_planar` and
`decode_wide` functions. Use `DerivedDecoder::new(&file, true)` to follow a
grid's direct child ID and read a tile of that child without decoding other
branches. `heif_core::mux_derived` writes a graph from compressed single-image
inputs, preserving shared references and each item's ordered transforms.
Use [`mux_derived_with_auxiliaries`](docs/direction-derived.zh-CN.md) for an
independent alpha image or ISO gain map attached to the root. Read these with
the full-image alpha or ISO HDR functions. For separate nested grids or
identity chains in the base, alpha and gain map, use
[`mux_derived_with_graphs`](docs/auxiliary-graphs.zh-CN.md).
Intermediate nodes must be opaque.
To write an Exif orientation on a single HEIC or AVIF image, enable `encode`
and use `encode_with_orientation`. Use `heif_core::mux_image_with_transforms`
to preserve compressed samples while adding ordered transforms.

For [HEIC and AVIF overlays](docs/overlay.zh-CN.md), use `heif_core::mux_overlay`
to place compressed images with signed offsets. Ordinary decoding returns
opaque RGB as in libheif. Use `OverlayDecoder::compose` to keep transparency
and respect premultiplied inputs. Use `mux_overlay_graph` for up to three
overlay levels. Pass opaque grids or identity chains as
[`OverlayItem::Derived`](docs/auxiliary-graphs.zh-CN.md) to reuse their
compressed tiles. To mix sRGB, Display P3 and BT.2020 layers in linear
light, call `OverlayDecoder::compose_linear` with the target primaries,
headroom and thread count. It returns straight RGBA16.
See the [144 single-level comparisons](docs/overlay.csv) and
[120 nested comparisons](docs/overlay-nested.csv). The latter include 48
libheif outputs rejected by both readers until the test removes an
incompatible `miaf` brand from a copy.

For [random access and Grid encoding](docs/grid.zh-CN.md), create
`GridDecoder::new(&file, true)` once and use `tile_id`, `decode_tile` or
`decode_visible_tile_rgba` with zero-based display indices. Pass `false`
for stored coordinates. Use `tiling().visible_rect(x, y)` to position the
visible pixels. When an alpha mask uses a different layout, the independent
unit can be the whole canvas. Use `tiling().visible_size()` for the final canvas.
The optional `decode_rgb_like_libheif()` and `decode_wide_like_libheif()`
match whole-image chroma resampling on opaque 8/10/12-bit grids.

For [native Grid planes](docs/grid-native.zh-CN.md), call `decode_planar`,
`decode_planar_with_alpha`, or the corresponding borrowed and buffer APIs.
`GridDecoder::decode_tile_planar` reads one tile, and
`decode_visible_tile_planar` applies the visible crop. Both also have
`_with_alpha` variants. A change in chroma phase can require 4:4:4 output.
With `encode`, use `encode_grid_planar` or `encode_grid_planar_with_alpha`
for a complete image. `GridEncoder::new_planar` and `add_planar_tile`
accept individual opaque tiles in any order. For independently encoded 8/10/12-bit
alpha, use `new_planar_with_alpha` and `add_planar_tile_with_alpha`.

[Ordered Grid transforms](docs/grid-custom.zh-CN.md) can be written with
`GridEncoder::finish_with_transforms` on both the canvas and individual tiles.
A single set of compressed tiles can produce several views. Use
`GridTransform::from_exif_orientation` for canonical rotation and mirror order.
For a pre-encoded ISO gain map, `heif_core::mux_iso_gain_map_grid_with_transforms`
checks the gain scale and optional full-image alpha against the displayed base.
HDR composition of a cropped or transformed grid can require a planar canvas.

With the `encode` feature, use `encode_grid` and `encode_grid_rgba` for a
whole canvas or `GridEncoder::add_tile` to submit tiles in any order.
`heif_core::mux_grid` and `mux_grid_with_alpha` reuse compressed samples.
Odd-sized lossy RGB and RGBA AVIF grids use 4:4:4 to avoid invalid subsampled geometry.

For [background compositing](docs/background.zh-CN.md), call
`image.composite(Background::CHECKERBOARD)` on an RGBA8 result or
`image.composite_at(bg, (left, top))` on a displayed tile. This honours
the premultiplication flag. `AlphaImage::composite_libheif` separately
reproduces libheif 1.23.7's full-range 1/13/6 same-depth decode behaviour,
including its 8-bit 4:2:2 and 4:4:4 paths that ignore the background.

### Apple HEIC gain maps and HDR

For an 8-bit HEVC grid with sRGB transfer (including Apple Display P3), a half-size monochrome gain map and explicit Apple XMP headroom, use the [HDR decoder](docs/heic-hdr.zh-CN.md). The result preserves the original primaries. Each channel is a little-endian 16-bit unsigned sample. Multiply its value by `headroom / 65535` to recover the linear intensity relative to SDR white.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.heic")?;
    let hdr = heif_heic::decode_hdr_with_threads(&file, 4)?;
    assert_eq!(hdr.rgb16_le.len(), 6 * hdr.width as usize * hdr.height as usize);
    Ok(())
}
```

Use `heif_heic::decode_gain_map(&file)` to read the oriented Y8 map alone, or `heif_core::ImageIndex::parse(&file)?.apple_gain_map()?` to inspect it without decoding pixels. The map can be a grid or an independent HEVC image with its own rotation and mirroring. Apple XMP version 0.2.0.0 is supported for this path. ISO-only gain maps, general ICC conversion and display tone mapping are outside this subset.

### ISO 21496-1 gain maps in HEIC

For an explicit ISO rendition, inspect the primary image's ordered `tmap` inputs with
`heif_core::ImageIndex::parse(&file)?.iso_gain_map()?`. Use
`heif_heic::decode_iso_gain_map(&file)` for the oriented Y8 plane. To reconstruct
linear light at the file's full alternate headroom, call

```rust
fn read_iso(file: &[u8]) -> Result<heif_heic::HdrImage, heif_heic::DecodeError> {
    heif_heic::decode_iso_hdr_with_threads(file, 4)
}
```

These entry points require HEIF `tmap` v0. They never substitute Apple XMP.
The RGB compositor takes an opaque HEVC image, grid or identity image. It accepts 8-bit sRGB bases and
[8/10-bit PQ or 10-bit BT.2020 HLG bases for reverse mapping](docs/heic-iso10.zh-CN.md). It reads one or three gain parameter sets.
With three sets, use
`decode_iso_gain_map_rgb` to obtain the oriented RGB8 map. Composition uses
separate R, G and B curves, including when the input is monochrome. The gain
map may be full, half or quarter size along each axis. Three sets also
support proportional scales between 1× and 4× after orientation. A labelled Samsung
4:2:0 gain grid with one parameter set contributes its Y plane. The result
has the same linear RGB16 layout as the Apple decoder. See the
[scalar camera tests](docs/heic-iso.zh-CN.md),
[RGB support and limits](docs/heic-iso-rgb.zh-CN.md),
[RGB gain-map performance](docs/heic-rgb-fast.zh-CN.md) and the
[local benchmark](benchmarks/heic-iso/README.md).

For a base with alpha, call `heif_heic::decode_iso_hdr_rgba_with_options(&file, options)`
or, for Apple gain maps on HEVC grids, `heif_heic::decode_hdr_rgba(&file)`.
Both return straight linear RGBA16 with the same alpha semantics as AVIF below.
See [transparent HEIC and AVIF validation](docs/gain-alpha.zh-CN.md).

### ISO 21496-1 gain maps in AVIF

Use `heif_avif::decode_iso_hdr(&file)` to render an opaque AV1 base
(single image or grid) to linear RGB16. Use `decode_iso_hdr_with_options` to select
display headroom, output primaries and a thread budget. The decoder accepts
8- and 10-bit sRGB bases and supports reverse mapping from PQ and HLG.

Read the gain samples separately with `decode_iso_gain_map` for Y8,
`decode_iso_gain_map_rgb` for RGB8 or `decode_iso_gain_map_rgb10_with_threads`
for a single coded RGB10 map. For composition, RGB8 maps can scale
independently on each axis from one eighth to twice the base dimensions. RGB10 maps
must match the base dimensions and have three sets of gain parameters.

For straight or premultiplied input, use `heif_avif::decode_iso_hdr_rgba_with_options(&file, options)`.
The returned `HdrRgbaImage::rgba16_le` contains four little-endian words per pixel.
RGB uses the same linear headroom as the opaque API. Alpha spans 0 to 65535
independently of headroom. Opaque inputs get full coverage. Premultiplied
bases are unassociated at the original alpha depth before linearisation and
gain. The default path returns straight samples and clears RGB at zero coverage
for associated inputs. Call `image.into_premultiplied_rgba16_le()` to consume
the result and obtain associated linear RGBA16. See the [official sample regression](docs/avif-alpha.zh-CN.md)
for the four PQ fixtures, reference comparisons and limitations.

For the libavif integer linear output convention, use
`heif_avif::decode_iso_hdr_rgba_libavif(&file, threads, display_headroom_stops)`.
This opt-in profile scales an 8-bit 4:2:0 gain texture in YUV before applying
it to a full-range 10-bit 4:4:4 PQ base. Output uses BT.2020 primaries and
clips at SDR white (`headroom == 1.0`). The default renderer preserves the
extended display range. See [results on both platforms](docs/avif-hdr.zh-CN.md).

See the [public AVIF samples and interoperability results](docs/avif-gain.zh-CN.md)
and [reproduction instructions](benchmarks/avif-gain/README.md).

### Encode an ISO gain map

With the `encode` feature, supply an aligned sRGB base and a linear-light
RGB16 rendition in the same primaries. This example estimates a three-channel
map at half width and height. Both dimensions must be even. For AVIF, replace
`heif_heic` with `heif_avif` in the import and use the AVIF crate’s `HdrImage`.

```rust
use heif_heic::{
    EncodeError, HdrImage, IsoBase, IsoEncodeOptions, derive_iso_gain_map, encode_iso_gain_map,
};

fn gain_still(sdr: &[u8], hdr: &HdrImage) -> Result<Vec<u8>, EncodeError> {
    let map = derive_iso_gain_map(sdr, hdr, 3, 2)?;
    let base = IsoBase::Sdr { width: hdr.width, height: hdr.height, rgb: sdr };
    let options = IsoEncodeOptions { threads: 4, ..Default::default() };
    encode_iso_gain_map(base, map.as_input(), options)
}
```

The defaults are Q90 for the base and lossless for the gain texture. Use
`IsoGainInput` to supply Y8 or RGB8 samples and per-channel parameters
directly. A reverse map can use `IsoBase::Hdr` with PQ or HLG and a
corresponding alternate colour description. The writer preserves the base
as the primary image and hides the gain. HEIC hides the tone-map item.
AVIF places it first in an `altr` group, followed by the base. The encoder
accepts 8-bit gain samples only. It does not copy EXIF, XMP, ICC profiles
or thumbnails from another file.

To add coverage, pass a **straight** base and an `IsoAlphaInput` to
`encode_iso_gain_map_with_alpha(base, gain, alpha, options)`. The mask
covers the visible canvas and is stored losslessly. Use one byte per sample
at 8 bits or little-endian words at 10 or 12 bits. For libavif interoperability
match the mask depth to the base (8 for sRGB, 10 for PQ or HLG).
`AlphaMode::Premultiplied` multiplies sRGB, PQ or HLG codes before chroma
subsampling and records the association. It leaves the gain texture unchanged.
For parallel SDR tiles use `encode_iso_gain_map_with_alpha_and_tile_workers`.
The compressed-input functions `heif_core::mux_iso_gain_map_with_alpha`
and `mux_iso_gain_map_grid_with_alpha` require pixels that already match
the supplied flag. See the [example and reference comparisons](docs/gain-alpha.zh-CN.md).

For compressed HEVC or AV1 inputs, `heif_core::mux_iso_gain_map` and
`mux_iso_gain_map_grid` reuse the coded samples without decoding them.
For tiled SDR bases, the default writer visits tiles in raster order.
To run up to four tiles at once, set `IsoEncodeOptions::tile_size` and call
`encode_iso_gain_map_with_tile_workers(base, gain, options, workers)`.
The total thread budget is shared across tiles. The gain is encoded
afterwards. Different worker counts can change the compressed bytes.
See [HEIC interoperability](docs/heic-gain-encode.zh-CN.md) and the
[decoder linkage and tile tests](docs/heic-gain-fast.zh-CN.md).

### ISO display targets and static HDR metadata

For a linear BT.2020 image on a display with twice the SDR white level, use
one stop of headroom. The result reports its actual headroom as a ratio.

```rust
use heif_heic::{HdrImage, HdrPrimaries, IsoHdrOptions, decode_iso_hdr_with_options};

fn render(file: &[u8]) -> Result<HdrImage, heif_heic::DecodeError> {
    decode_iso_hdr_with_options(file, IsoHdrOptions {
        threads: 4,
        display_headroom_stops: Some(1.0),
        output_primaries: Some(HdrPrimaries::Bt2020),
    })
}
```

The default keeps the original primaries and full alternate headroom.
A display request is clamped between the two headrooms. At the base
endpoint, both offsets are bypassed. A decreasing headroom applies a
negative gain weight. PQ and HLG use 203 cd/m² diffuse white. HLG uses
a 1000 cd/m² reference display with system gamma 1.2. The decoder retains
all 10 bits in each RGB strip. When
`use_base_colour_space` is false, gain applies in the primaries signalled
by the tone-mapped item, before conversion to the output. For explicit conversion,
the source must have known sRGB, Display P3 or BT.2020 primaries in NCLX
or a supported display matrix ICC profile. Red, green and blue curves
may differ. The ISO renderer accepts sampled, gamma, identity and ICC
parametric curves. Conversion precedes clipping.

For the primary grid alone, `decode_icc_bt2020_with_threads(file, 4)`
also accepts perceptual A2B0 LUTs. It returns linear BT.2020 at unit
headroom. The LUT path supports mft1 with XYZ or Lab PCS and mft2 with
XYZ PCS. Auxiliary gain and arbitrary output profiles are outside this path.

### Export PQ and HLG

To export the result of `render` above, supply its output primaries.
The optional `encode` feature requires a 10-bit-capable x265 build.

```rust
use heif_heic::{EncodeMode, HdrImage, HdrPrimaries, HdrTransfer, encode_hdr_with_threads};

fn pq_still(image: &HdrImage) -> Result<Vec<u8>, heif_heic::EncodeError> {
    encode_hdr_with_threads(image, HdrPrimaries::Bt2020, HdrTransfer::Pq,
                            EncodeMode::Lossy(90), 4)
}
```

Use `HdrTransfer::Hlg` for HLG. This writes one opaque 10-bit HEIC using x265 `main10-intra` (HEVC Range Extensions), with
limited-range BT.2020 4:2:0 and matching NCLX and HEVC VUI. Lossless
encoding preserves the quantized YCbCr planes. RGB quantization and
chroma downsampling can change pixels. There is no gain map in the file.
For full-range RGB10 alone, `image.into_bt2020_10bit_with_threads(
HdrPrimaries::Bt2020, HdrTransfer::Hlg, 4)` reuses the RGB16 allocation.
See [validation and benchmarks](docs/heic-icc.zh-CN.md).

For static light levels and mastering data, call
`index.hdr_metadata(index.primary_id())?` on a `heif_core::ImageIndex`.
Query the tone-map item separately by its own ID. The optional `mdcv`
record exposes `decode()` for xy coordinates and luminances in cd/m².
Use `cargo run -p heif-core --example inspect-iso -- --properties <file>`
to list all three records, including on the supported malformed Huawei
layout. A failed strict parse still returns a nonzero status.
On x86-64 with AVX2 and little-endian ARM64 with NEON, the compositor
batches interpolation, primary conversion and RGB16 writes for eligible
single-channel maps and for three-channel maps at full, half and quarter
resolution. Selected fractional and reverse paths use double-precision SIMD.
See the [fractional and reverse tests](docs/heic-iso-advanced.zh-CN.md).
See the [native measurements and sample coverage](docs/heic-neon.zh-CN.md). Short HDR grids may use fewer
concurrent decoders than the requested thread limit to reduce peak memory.
See the [display tests and limitations](docs/heic-display.zh-CN.md) and
[BT.2020 performance results](docs/heic-bt2020.zh-CN.md).

### OPPO local HDR and HEIF metadata diagnostics

Enable the optional `oppo` feature of `heif-heic` for the tested OPPO HEIC
variants. Install libturbojpeg 2.0 or later (`libturbojpeg0-dev` on Debian)
when building this feature or running all-feature tests.

```rust
fn read_oppo(file: &[u8]) -> Result<heif_heic::HdrImage, heif_heic::DecodeError> {
    heif_heic::decode_oppo_hdr_with_threads(file, 4)
}
```

`decode_oppo_gain_map` returns the RGB8 map. The decoder uses a matched
pair of local JPEG data and gain parameters indexed by the v1 `jxrs`
directory. A retained source JPEG can have a different crop or orientation.
Use `heif_core::OppoGainMap::parse(file)?` to inspect a local record and
call `source_metadata()` on the returned map to inspect the optional ISO APP2 data. This vendor interpretation has no display fidelity claim.

For metadata-only screening, run
`cargo run -p heif-core --example inspect-iso -- /path/to/photo.heic`.
`heif_core::IsoGainMapDiagnostics::inspect` can report invalid denominators
and inconsistent HDR Vivid lengths even when strict decoding fails. The
diagnostics API returns observations only. It cannot supply a decoded gain
map or infer missing coefficients.

### Huawei HEIC gain maps

For the tested Mate 80 Pro and Pura 70 Pro+ profiles, use
`decode_iso_gain_map` and `decode_iso_hdr_with_threads`. The decoder checks
the linked HDR Vivid record and the chroma of the decoded map. The latter
profile also permits proportional, non-integer scaling within 2× to 4×.

For the specific damaged Mate 70 Pro profile, `heif_core::HuaweiGainMap::parse`
checks the two inconsistent records and the auxiliary graph. The strict ISO
decoder still rejects the file. Use `heif_heic::decode_huawei_gain_map` for
its Y8 samples or `decode_huawei_sdr_with_threads` for the SDR base.
`decode_huawei_hdr_with_threads(file, curve, workers)` requires a caller-supplied
`HuaweiGainCurve`. The file contains no usable copy of the original curve.
See the [camera tests and calibration limits](docs/heic-huawei.zh-CN.md).

### Independently coded base images

AVIF respects a file's `a1op` when dav1d can decode the selected operating point
as one picture with the declared dimensions and sampling. For an independent
opaque item without transforms, use
`heif_avif::decode_item_planar_at_operating_point(data, id, point, threads)`
to request a specific point. It must agree with an explicit `a1op`.
A missing enhancement layer still fails default decoding.

For an `avis` sequence, default decoding requires a primary selected by `pitm`.
Without it, `heif_core::PrimaryItem::avis_still(data)?` can identify a single
standalone AV1 item. Pass its ID to `heif_avif::decode_item_planar` or
`heif_avif::decode_item`. See [the four official cases](docs/avif-alpha.zh-CN.md#原先双方拒读的四份主图).

To read an AVIF animation explicitly, use `heif_core::AvifTrack::parse(data)` for the
borrowed sample index or iterate `heif_avif::SequenceDecoder::new(data)?`.
Each frame owns its native-depth color image and optional monochrome `alpha`
and `depth` planes. Alpha retains its coded range. Call
`frame.expand_alpha_to_full_range()?` for libavif-style coverage.
The decoder plays one pass by default. Use
`SequenceDecoder::with_playback(data, threads, max_plays)?` to repeat the
edited timeline up to a positive limit. Edits can trim frames, change speed,
hold one picture, reorder segments or leave gaps. A partial final pass counts
toward the playback limit. The zero-based `frame.index` restarts each
pass. `frame.sample_index` identifies the physical sample. PTS accumulates
across passes in `decoder.timescale()` ticks per second. A seek into a
gap leaves the cursor in place and returns an error.

`SequenceDecoder::with_options` accepts `SequenceOptions`. Set `threads` and
`frame_delay` to 4 for frame-parallel color decoding, or `ignore_edit_list`
to true for a single physical pass after validating the edits. The default
frame delay is 1. Each segment drains before the next starts.
The default parser selects a unique non-fragmented AV1 picture or video track, matches auxiliary
tracks by reference and timing, and reports coexisting audio track IDs.
For random access, convert the decoder with `let mut cursor = decoder.into_cursor();`.
Both `cursor.seek_frame(number)?` and `cursor.seek_timestamp(pts)?` return the
requested frame and leave `next()` at its successor. Numbering starts at zero
across all configured passes. Timestamp intervals include the first presentation tick
and exclude the end. `cursor.last_seek_start()` reports the actual pass-local
start shared by color, alpha and depth after any fallback.
See [the eleven official inputs and remaining limits](docs/avif-sequence.zh-CN.md).

For HEIC animations, `heif_core::HeicTrack::parse(data)?` indexes the
compressed samples independently of the still cover. Use
`heif_heic::SequenceDecoder::new(data)?` for one pass or
`heif_heic::SequenceDecoder::with_playback(data, threads, max_plays)?`
for bounded playback. Each frame owns its native color and optional
monochrome alpha and depth planes. Divide `frame.pts` and `frame.duration`
by `decoder.timescale()` to convert presentation ticks to seconds.
The decoder keeps HEVC references across pictures and drains each edit.
Use `decoder.into_cursor()` with `seek_frame` or `seek_timestamp` as for AVIF.
HEIC checks the restart sample on every synchronized track and falls back
to an earlier sample when a sync flag is insufficient. An aligned `thmb`
track is indexed separately. The default decoder requires a unique non-fragmented
`hvc1` main picture or video track. `samples()` keeps decode order and exposes `dts`
and `decode_duration`. `composition_time` applies `ctts` before edits.
The iterator returns frames in display order, including reordered B pictures.
See [the 24-frame comparison](docs/heic-sequence.zh-CN.md),
[eight public seek tests](docs/heic-seek.zh-CN.md) and
[the reorder and drain checks](docs/heic-reorder.zh-CN.md) for open GOPs,
clipped edits, independent track order and differences from libheif.
For both formats, `track.timescale` describes the original sample table.
`track.presentation_timescale()` also represents fractional cuts and rate
changes exactly. Use `pass_frame_count(pass)`, `pass_frame_timing(pass, index)`
and `pass_frame_at_pts(pass, ticks)` for pass-local queries, including a clipped
last pass. Read `track.sample_entry(frame.sample_index)` and
`track.sample_color(frame.sample_index)` for the current configuration.
A clean sync boundary can change bit depth and native dimensions.
Read `track.sample_dimensions(frame.sample_index)` for the active size.
For [AV1 and HEVC in one track](docs/sequence-dynamic.zh-CN.md), use
`heif_sequence::SequenceDecoder::with_track(&file, id, threads, max_plays)`.
It dispatches each run to dav1d or libde265 and supports `seek_frame` and
`seek_timestamp` directly. Use `SequenceEdit::reverse(duration, media_end, 65536)`
for 1× reverse playback from an exclusive media boundary. [Playback tests](docs/sequence-timeline.zh-CN.md)
compare original media and presentation results independently.

[External playback tests](docs/sequence-players.zh-CN.md) cover 12 public
animations and 28 two-track remuxes. FFplay 7.1.5 played only the first pass
of a repeated edit. GStreamer 1.26.2 `playbin` required a `vide` track in
this set. Storing two six-frame runs explicitly delivered 12 color frames
in both players. libheif 1.23.7 returned no Alpha on these `vide` tracks.
The default reader rejects one legacy AVIF with an untyped auxiliary track.

For [older AVIF animations](docs/sequence-legacy-alpha.zh-CN.md), opt in with
`heif_avif::SequenceDecoder::with_legacy_alpha(&file, Default::default())`.
The two `pict` tracks must share their initial samples with the primary
image and its explicitly typed Alpha item. A monochrome track alone cannot
establish transparency. All five masks in the Chromium fixture matched
libavif and Chromium. libheif returned only color.

For [player export](docs/sequence-export.zh-CN.md), call
`track.export_for_player(Default::default())` on an AVIF or HEIC track.
This copies compressed samples into a single `pict` pass. Set
`PlayerExportOptions.handler` to `VisualHandler::Video` for GStreamer
`playbin` and cap infinite playback with `max_plays: Some(2)`.
A cut requiring preroll or empty time fails unless `allow_edits` is set.
Players that ignore edits may show hidden frames. With `encode` enabled,
`SequenceEncoder::export_lossless_for_player` writes only the visible
frames of a gapless cut. It preserves native Alpha and can increase file size.

[Joint export](docs/sequence-joint.zh-CN.md) also preserves depth, fixed
calibration and local `mp4a` audio. Audio keeps its own clock and
plays once. HEVC B pictures retain decode order. Independent AV1 key frames
can move to display order without re-encoding. Use
`heif_sequence::SequenceDecoder::into_rgba8` for automatic straight Alpha.
For players that ignore auxiliary tracks, the [alpha_playback example](crates/heif-sequence/examples/alpha_playback.rs)
writes a visual-only PNG/MOV or APNG preview via FFmpeg, including variable frame rates.

[AV1 tile boundaries and HEVC non-output samples](docs/sequence-remux.zh-CN.md)
are handled during export, including resolution changes at independent
description boundaries. Some players still display HEVC reference pictures
marked as non-output. For gapless picture and Alpha tracks, the explicit
lossless export above retains each frame's native size and removes those
pictures. See the [player results](docs/sequence-remux.csv).

[Audio edits](docs/sequence-audio.zh-CN.md) support encoder priming, gaps and
multiple `mp4a` descriptions. `SequenceMuxer::copy_audio_clip` trims the
existing presentation. Set `allow_edits` when re-exporting it. This preserves
all source packets, including audio outside the selected range.
`SequenceMovie::audio_windows` gives the audible sample intervals for a
decoder returning untrimmed PCM.

For [multiple tracks](docs/sequence-tracks.zh-CN.md), enumerate
`heif_core::SequenceMovie::parse(&file)?.tracks()` in file order.
Use `SequenceDecoder::with_track(&file, id, threads, max_plays)` with the
track ID. ID 0 selects the first enabled main `pict` or `vide` track.
`movie.samples(id)` returns physical packets, including binary `meta/urim`
samples. Use `track.targets(*b"cdsc")` and `movie.referring_tracks(id, *b"cdsc")`
to follow metadata references in either direction.

For sequence writing, see [Encode a HEIC or AVIF animation](#encode-a-heic-or-avif-animation).

For independently coded images, the default `decode` entry point expects a primary picture without stored alpha. HEIC and AVIF apply a clean aperture, rotation and mirroring in association order to packed and planar output. Each alpha item has its own transforms. Depth and custom auxiliary images may be present. Plain RGB and planar decoding reject stored alpha. Use `decode_rgba` for an 8-bit primary with optional alpha or a 10/12-bit HEIC primary with alpha. A crop starting between chroma samples can promote subsampled colour to 4:4:4. Full- and limited-range color conversion use AVX2 when available on x86-64 and scalar code elsewhere.

On Linux x86-64, both decoder crates enable `prefault` by default. When copying decoded pixels into a new buffer, this requests writable pages with `madvise(MADV_POPULATE_WRITE)` from 64 KiB for 10/12-bit planar output and 1 MiB for 8-bit planar or AVX2 RGB8 output. New planar and lossless encoding paths also request writable pages for staging buffers of at least 128 KiB. Linux before 5.14 or a returned error falls back to ordinary writes.

On Linux x86-64 with `prefault`, the HEIC decoder can reuse the RGB8 buffer for pairs of YUV rows until the decoder releases the original planes. This applies to independent full-range I420 images with even dimensions, at least four rows and an RGB output from 256 KiB to less than 1 MiB on AVX2. HEIC RGB8 grids of at least 1 MiB use zeroed memory so the tile workers can populate pages as they write. For grids of 16 MiB or larger the decoder also hints `MADV_HUGEPAGE` on whole pages.

The shared HDR decoder uses a separate strategy for RGB16 canvases of at least 16 MiB. It requests zeroed memory and usually hints `MADV_HUGEPAGE` for whole pages within the buffer. RGB gain-map composition skips this hint when the worker budget covers all output bands. For progressive AVIF composition on Linux x86-64 and ARM64, zeroed canvases start at 256 KiB with the same feature enabled. Complete pages of consumed gain rows can be discarded with `MADV_DONTNEED`. Resampling retains boundary rows for interpolation. Small fractional AVIF gain maps are shared read-only across tiles. These calls are optional. The public gain-map decoder always returns the complete image. If your sandbox forbids this call, set `default-features = false` on both decoder dependencies and check that no other dependency enables `heif-pixels/prefault`.

For both HEIC and AVIF, `decode` and `decode_with_threads` produce RGB8. Use `decode_planar` to keep the original depth and sampling. Its buffer contains Y, followed by U and V for color images, with tightly packed rows. For 10- and 12-bit formats, read the low 10 or 12 bits of each little-endian 16-bit word. The 12-bit variants are `I400p12`, `I420p12`, `I422p12` and `I444p12`. No HDR tone mapping is applied.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.avif")?;
    let image = heif_avif::decode_planar(&file)?;
    println!("{} × {} {:?}", image.width, image.height, image.format);
    Ok(())
}
```

To keep packed pixels in a reusable buffer, pass a mutable slice to `decode_planar_into` in either decoder. The return value describes the visible image. Only the first `byte_len` bytes are overwritten. Size a buffer with `PlanarInfo::required_bytes` if you know the display dimensions and format. A short slice remains unchanged and returns `DecodeError::OutputTooSmall { required }`. Retrying decodes the file again.

To inspect native pixels without a full-frame copy, use `with_decoded_planes` in either decoder. Rows exclude padding. A 10- or 12-bit sample occupies the low bits of a native-endian 16-bit word. References cannot escape the callback. The backend retains its frame until the callback returns.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.heic")?;
    let luma_bytes = heif_heic::with_decoded_planes(&file, |view| {
        view.row(0, 0).map(|row| row.len())
    })?;
    println!("First luma row in bytes: {luma_bytes:?}");
    Ok(())
}
```

See [12-bit HEIC and AVIF across all four layouts](docs/p6-12bit.zh-CN.md), [monochrome, 4:2:2 and native plane access](docs/p6-planes.zh-CN.md), [HEIC decoding](docs/heic-decode.zh-CN.md), [AVIF 8-bit 4:2:0](docs/avif-decode.zh-CN.md), [AVIF 10-bit 4:2:0 and 8-bit 4:4:4](docs/p6.zh-CN.md) and [10-bit HEIC 4:2:0 and AVIF 4:4:4](docs/p6-depth.zh-CN.md).

### Wide output and pixel operations

For both codecs, `decode_wide(&file, WideFormat::RgbLe)` returns packed 16-bit words. Select `RgbBe`, `RgbaLe` or `RgbaBe` for the other layouts. Read the low `bit_depth` bits of each word. 8-bit inputs expand to 10 bits. 10- and 12-bit inputs retain their original depth. `decode_wide` accepts opaque pictures and fills the alpha channel with the maximum value. For an optional stored alpha channel use `decode_wide_rgba(&file, WideFormat::RgbaLe)` or `RgbaBe`. It returns the wide image and the premultiplication flag. Use `PlaneView::write_wide_rgb` for a caller-owned output.

`PlaneView::copy_to_planes` and `PlanarImage::from_planes` accept a separate byte stride per plane. `Image::scale` and `PlanarImage::scale` use nearest-neighbour sampling. The planar type also provides `crop`, `extract_area`, `extend_with_zero` and `resample_chroma`. Choose `ChromaFilter::Bilinear` or `Nearest` for 4:2:0 or 4:2:2 to 4:4:4, and `Average` for the reverse operation. The format must retain the same bit depth.

### Collections, thumbnails, alpha and depth

`heif_core::ImageIndex::parse(&file)` lists top-level IDs, thumbnails, auxiliary images and references. Use `file_with_primary(id)` to select an eligible independent picture in a new copy. Use `alpha_image_id(id)`, `depth_image_id(id)` and `other_auxiliary_images(id)` to distinguish auxiliary types. The codec adapters support `decode_item`, `decode_item_planar`, `decode_item_rgba`, `decode_item_wide_rgba` and `decode_item_planar_with_alpha` by ID.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("collection.avif")?;
    let index = heif_core::ImageIndex::parse(&file)?;
    for item in index.top_level_images() {
        for id in index.thumbnails(item.id) {
            let image = heif_avif::decode_item(&file, id)?;
            println!("Thumbnail {id} is {} × {}", image.width, image.height);
        }
    }
    Ok(())
}
```

Use `heif_core::mux_images` to combine 1–1000 canonical independent images from these encoders without recompression. IDs start at 1 in input order. Choose a primary image by ID. The codec must be the same throughout the collection. You can mix RGB8 and 8/10/12-bit native images with different sampling and color layouts. The resulting collection is limited to 100 distinct properties and 256 MiB. See [supported layouts and reference checks](docs/p7-collections.zh-CN.md).

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a = std::fs::read("first.avif")?;
    let b = std::fs::read("cover.avif")?;
    let c = std::fs::read("last.avif")?;
    let file = heif_core::mux_images(&[&a, &b, &c], 2)?;
    assert_eq!(heif_core::ImageIndex::parse(&file)?.primary_id(), 2);
    std::fs::write("collection.avif", file)?;
    Ok(())
}
```

For editable collections, start with `heif_core::ImageCollection::new(&files, primary_id)` or reopen a canonical collection with `ImageCollection::from_file(&file)`. Use `append` or `replace` for single images. Use `set_primary`, `set_thumbnail`, `set_alpha`, `set_depth` or `detach` to edit relationships. Call `write()` to rebuild the container with the selected primary's brands and unchanged compressed packets. The editor accepts a limited layout and rejects unsupported metadata and references.

A top-level picture can have multiple thumbnails, one matching alpha plane and a monochrome depth image of a different size or depth. `decode_depth(&file, master_id)` reads the associated depth image in its native format. Use `ImageIndex::depth_representation(master_id)` to read depth SEI and `ImageIndex::camera_intrinsics(depth_id)` for that item's own `cmin`. On a full-range depth plane, `depth_distance_at(x, y, &representation, stereo)` returns axial Z in the calibration's units. Uniform disparity requires rectified stereo parameters. Nonlinear curves are preserved without inferring a distance. See the [editing example, limits and reference checks](docs/p7-relationships.zh-CN.md).

With `encode` enabled, `encode_with_thumbnail(&image, mode, max_edge)` includes a smaller RGB8 image when needed. `heif_core::mux_collection(&first, &second, 2)` joins two canonical, same-codec RGB8 files from these encoders with matching layouts, selecting the second as primary. `mux_thumbnail` accepts a smaller second image.

Use `encode_rgba(&rgba, width, height, mode, premultiplied)` to write RGBA8 and `decode_rgba(&file)` to recover samples and the premultiplication flag. Set the flag only for samples already premultiplied by the caller. The short form applies one quality setting to both color and alpha. Lossy encoding can change alpha. As in libheif, HEIC alpha uses x265’s automatic thread settings by default. Use `encode_rgba_with_threads(&rgba, width, height, mode, premultiplied, threads)` to bound both sequential passes. An explicit thread budget can change the encoded bytes. See [scope, reference checks and known differences](docs/p6-pixels-p7.zh-CN.md).

For exact opacity alongside lossy color, pass `AlphaOptions` to either encoder. The following example uses a straight RGBA8 image.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use heif_avif::{AlphaOptions, EncodeMode, decode_rgba, encode_rgba_with_options};
    let rgba = [20u8, 80, 90, 137].repeat(65 * 67);
    let mut options = AlphaOptions::new(EncodeMode::Lossy(80));
    options.alpha = EncodeMode::Lossless;
    let file = encode_rgba_with_options(&rgba, 65, 67, options)?;
    let image = decode_rgba(&file)?;
    assert!(image.rgba.chunks_exact(4).all(|pixel| pixel[3] == 137));
    Ok(())
}
```

`encode_planar_with_alpha(&color, &alpha, options)` takes full-range NCLX 1/13/6 native color and one full-resolution monochrome alpha plane of the same depth. Use one byte per 8-bit sample or little-endian words for 10 or 12 bits. Independent HEIC alpha quality extends the upstream x265 plugin.

- `decode_planar_with_alpha(&file)` returns owned pixels for both images.
- `decode_planar_with_alpha_into(&file, &mut color, &mut alpha)` reuses two caller-owned slices. It checks both sizes before writing and returns the color layout and premultiplication flag.
- `with_decoded_alpha_planes(&file, |color, alpha, premultiplied| ...)` lends native rows for the callback only.

The alpha plane must match the codec and dimensions. Use
`encode_planar_with_alpha_depth(&color, &alpha, alpha_bit_depth, options)`
to choose its own 8-, 10- or 12-bit precision. The owned result reports
`alpha_bit_depth`. Borrowed views also report independent depths.
`decode_planar_with_native_alpha_into` returns two native layouts and a flag.
The existing single-layout reuse API adjusts coverage to the color depth.

### Image and sample metadata

Use `ImageIndex::text_item_ids` and `text_item` for UTF-8 captions and language tags.
`item_metadata` returns TAI, GIMI and OMAF properties. `AnnotationWriter` updates
self-contained stills and movie covers without transcoding. Use `replace_text`
to keep a caption's ID and targets. For animations, use
`SequenceMovie::track_metadata` and `SequenceMuxer::set_track_metadata` in decode
order. Auxiliary data can be contiguous or interleaved with the media samples.
To update a track in an existing unfragmented movie, edit its `TrackMetadata`
and pass its track ID and metadata to `SequenceMovie::rewrite_annotations`.
This returns a new file and preserves the encoded samples. See the [metadata examples](docs/annotations.zh-CN.md)
and [compressed captions and movie edits](docs/annotation-updates.zh-CN.md).

### Regions and masks

Use `ImageIndex::region_item_ids(image_id)` and `region_item(id)` to read
points, rectangles, ellipses, polygons, polylines and masks. Map reference
coordinates with `region_transform`. Use `libheif_region_transform` to
reproduce libheif 1.23.7's quarter-turn X coordinate behavior. Both return
signed extents. `decode_region_mask` in either codec crate extracts the
native plane without resizing it to the region.

`RegionWriter::add_encoded_mask` imports an AV1 or HEVC image and its derived
inputs without transcoding. `heif_sequence::decode_region_mask` selects the
codec from the mask, so the image and mask can use different codecs. See the [228 comparisons and examples](docs/regions.zh-CN.md).

### Choosing RGBA precision

HEIC and AVIF default to `AlphaPrecision::Preserve`. In wide RGBA all channels
use the greatest of 10, the color depth and the stored alpha depth. Read
`image.bit_depth` after decoding. An 8-bit picture with 12-bit coverage now
returns RGBA12 in the same eight bytes per pixel. The renderer rescales its
RGB10 values in place to the 12-bit range. Alpha is mapped directly from its
source range with rounding to nearest. This can also change an expanded
8-bit mask by one code. Fixed RGBA8 rounds alpha to 8 bits by default.
It accepts 8-bit color in both codecs and 10/12-bit HEIC color when
an alpha image is present. To match libheif, use the explicit policy below.

Use `AlphaPrecision::Libheif` for the previous byte layout and values,
including the reduction to 256 coverage levels with an 8-bit base.

```rust
use heif_avif::{AlphaPrecision, WideFormat, decode_wide_rgba, decode_wide_rgba_with_precision};

let (image, stored) = decode_wide_rgba(&file, WideFormat::RgbaLe)?;
let (reference, flag) = decode_wide_rgba_with_precision(
    &file, WideFormat::RgbaLe, AlphaPrecision::Libheif,
)?;
assert_eq!(stored, flag);
```

The same policy applies to `decode_rgba_with_precision`, the `decode_item_*`
variants and the `*_with_threads_and_precision` variants. It does not change
planar output, HDR rendering or the stored premultiplication flag.

`RgbaImage::convert_alpha(AlphaMode::Straight)` converts premultiplied RGB8
in place and updates its flag. For wide RGBA, call
`image.convert_alpha(stored.into(), AlphaMode::Premultiplied)` with
the flag returned by the decoder. Conversion rounds to nearest, saturates
unassociated samples and clears RGB at zero coverage. Changing the
container flag alone leaves the samples untouched.

See the [mixed-depth and HDR results](docs/alpha-depth.zh-CN.md)
and the [same-depth performance report](docs/p7-alpha.zh-CN.md).

## Choose a planar encoder

The default encoders remain libaom for AVIF and x265 for HEIC. Enable
`heif-avif/rav1e`, `heif-avif/svt` or `heif-heic/kvazaar` to [select a different encoder](docs/alt-encoders.zh-CN.md).
Each feature includes `encode` and requires the corresponding native library.
Use `encode_planar_with_backend` for stills, `encode_planar_with_alpha_backends`
for separate color and Alpha choices, or call `SequenceEncoder::set_backends`
before the first frame. A disabled or incompatible encoder returns an error.
SVT requires 8/10-bit 4:2:0 input. Select libaom for its monochrome Alpha.
Kvazaar supports one active encoder per process. Pair it with x265 for animation Alpha.

## Encode a HEIC image

Enable `heif-heic/encode` for a complete HEIC file from packed RGB8. The `encode` function produces a single opaque, full-range, 8-bit 4:2:0 picture. The default build keeps x265 optional.

```sh
sudo apt-get install -y build-essential pkg-config libde265-dev libx265-dev
cargo test --locked -p heif-heic --features encode
cargo run --release --locked -p heif-heic --features encode --example encode-heic \
  -- 1920 1080 80 < frame.rgb > image.heic
```

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rgb = vec![128u8; 321 * 241 * 3];
    let file = heif_heic::encode(&rgb, 321, 241, 80)?;
    std::fs::write("image.heic", file)?;
    Ok(())
}
```

Use `encode_with_threads(rgb, width, height, quality, threads)` for 1–64 threads. Quality 0–100 is lossy. The benchmark explicitly selects `medium` in upstream libheif to match the fixed Rust preset. Upstream defaults to `slow`. Odd dimensions and small images use edge replication and a clean aperture. With x265 build 199 (3.5) or newer, the encoder matches libheif's 16, 32 or 64 pixel coding tree unit (CTU) based on the shorter visible edge. Older builds keep CTU 64 and can produce different files for small images. See [HEIC encoding](docs/heic-encode.zh-CN.md) and [small-image results](docs/p6.zh-CN.md).

## Encode an AVIF image

Enable `heif-avif/encode` to write a complete AVIF from packed RGB8. The `encode` function produces an opaque SDR still image with full-range 8-bit 4:2:0 output. Install the dav1d development files for this crate and libaom development files for encoding.

```sh
sudo apt-get install -y build-essential pkg-config libdav1d-dev libaom-dev
cargo test --locked -p heif-avif --features encode
# Input is exactly width × height × 3 raw bytes, without a file header.
cargo run --release --locked -p heif-avif --features encode --example encode-avif \
  -- 1920 1080 80 < frame.rgb > image.avif
```

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rgb = vec![128u8; 320 * 240 * 3];
    let avif = heif_avif::encode(&rgb, 320, 240, 80)?;
    std::fs::write("image.avif", avif)?;
    Ok(())
}
```

Use `encode_with_threads(rgb, width, height, quality, threads)` to set the thread budget. Quality ranges from 0 through 100. Chroma subsampling can change RGB pixels even at 100.

## Encode a HEIC or AVIF animation

To combine several tracks of the same codec, call
`encoder.finish_into(&mut mux, VisualHandler::Video)` or use
`VisualHandler::Picture` for an image sequence. Each call returns a track ID.
`SequenceMuxer::add_uri_track` adds timed binary data with its own clock.
The [multi-track example](docs/sequence-tracks.zh-CN.md) links one metadata
track to two visual tracks before calling `mux.finish()`.

Use `encoder.set_edits(list)?` before the first frame to set a separate
movie clock. For example, a 1,000 Hz source played at 1.5× for 100 movie ticks
at 600 Hz consumes 250 source ticks. With `SequencePlays::Finite(3)`, the
following list plays two full passes and 29 movie ticks of the last pass.

```rust
use heif_core::{SequenceEdit, SequenceEditList};

let list = SequenceEditList::new(600, &[SequenceEdit {
    duration: 100,
    media_time: Some(0),
    rate: 98_304, // signed 16.16, 1.5 times normal speed
}], Some(29)).unwrap();
```

`rate: 0` holds one picture. `media_time: None` inserts a gap. Use
`SequenceWriter::finish_with_descriptions` for separately encoded segments.
Supply one-based configuration indices in physical sample order per track.
The pixel encoder still uses a fixed layout. For readers with limited edit
support, write continuous playback directly into the frame durations.

Enable the `encode` feature on `heif_avif` or `heif_heic`. Each track keeps
its own codec state. Submit `PlanarImage` frames in display order and call
`finish` to drain delayed frames and write the movie index.

```rust
use heif_avif::{EncodeError, PlanarImage, SequenceEncoder, SequenceEncodingOptions, SequencePlays};

fn animation(a: &PlanarImage, b: &PlanarImage) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::new(SequenceEncodingOptions {
        timescale: 1_000,
        plays: SequencePlays::Finite(2),
        keyframe_interval: 12,
        ..Default::default()
    })?;
    encoder.push_frame(a, None, 40)?;
    encoder.push_frame(b, None, 80)?;
    encoder.finish()
}
```

For HEIC, change the import to `heif_heic`. With this clock the two frames
last 40 and 80 ms and the full animation plays twice. Pass `Some(&mask)`
on every frame for straight, monochrome alpha. Its bit depth may differ
from the picture's. Each encoder instance takes a fixed native layout.
To join closed GOPs, use `SequenceWriter::finish_with_descriptions` and
`SequenceConfig::with_dimensions`. The writer uses `msf1` for mixed codecs.
FFmpeg 7.1.5 skips samples of the second codec in these files.
Use `keyframe_interval: 1` for independent frames. Add a still before
the first frame via `set_cover`, `set_cover_with_alpha` or `set_encoded_cover`.
The last method accepts a same-codec `ImageCollection` or an individual
still, including a Grid, identity or overlay graph. The visible stills
retain their own IDs, primary selection, dimensions and depth metadata.
Read them through `ImageIndex::top_level_images()` and the item APIs.
See [144 album and depth comparisons](docs/sequence-depth.zh-CN.md).

For already premultiplied frames, call `set_premultiplied(true)` before
the first frame. Pass a matching monochrome mask on every frame. The
encoder preserves the supplied samples. `push_frame_with_depth` adds
an optional lossless monochrome plane of the same size, even without
alpha. Color, alpha and depth may each have a different bit depth.

```rust
use heif_avif::{AlphaImage, EncodeError, PlanarImage, EncodeMode, SequenceEncoder};

fn animation(
    poster: &AlphaImage,
    frames: &[(PlanarImage, PlanarImage, PlanarImage, u32)],
) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::new(Default::default())?;
    encoder.set_cover_with_alpha(poster, EncodeMode::Lossless)?;
    encoder.set_premultiplied(true)?;
    for (color, alpha, depth, ticks) in frames {
        encoder.push_frame_with_depth(color, Some(alpha), Some(depth), *ticks)?;
    }
    encoder.finish()
}
```

Read `SequenceFrame.premultiplied` and `SequenceFrame.depth` on playback.
For fixed calibration, use `finish_into` followed by
`SequenceMuxer::add_depth_calibration(depth_id, &calibration)`. Read it
through `SequenceMovie::depth_calibration(depth_id)`. The URI metadata
payload is a [project extension](docs/sequence-depth.zh-CN.md#calibration-v1).
libheif 1.23.7 reads the raw bytes. It does not interpret this convention.

In [160 two-way tests](docs/sequence-auxiliary.zh-CN.md) both readers
returned the same cover pixels, frame samples and durations. libheif
1.23.7 exposes `prem` as a track reference but leaves the decoded frame
flag unset. Its public API can read depth tracks but cannot create them
directly. Eight upstream HEIC encodes changed some 10-bit alpha samples.

For HEIC with B pictures, keep calling `push_frame` in display order.
The encoder writes the actual decode order and signed `ctts` offsets.

```rust
use heif_heic::{EncodeError, EncodeMode, PlanarImage, SequenceEncoder, SequenceEncodingOptions};

fn heic_with_cover(
    cover: &PlanarImage,
    frames: &[(PlanarImage, u32)],
) -> Result<Vec<u8>, EncodeError> {
    let mut encoder = SequenceEncoder::with_b_frames(SequenceEncodingOptions::default(), 2)?;
    encoder.set_cover(cover, EncodeMode::Lossless)?;
    for (image, millis) in frames {
        encoder.push_frame(image, None, *millis)?;
    }
    encoder.finish()
}
```

The default constructor keeps low-delay encoding. `with_b_frames` uses
closed GOPs and flat B pictures. To choose the GOP structure and composition
timing independently, use `with_gop`.

```rust
use heif_heic::{CttsVersion, EncodeError, HevcGopOptions, SequenceEncoder};

fn open_gop_encoder() -> Result<SequenceEncoder, EncodeError> {
    SequenceEncoder::with_gop(Default::default(), HevcGopOptions {
        b_frames: 3,
        open_gop: true,
        b_pyramid: true,
        ctts_version: CttsVersion::V0,
    })
}
```

Allow up to 16 consecutive B pictures and reserve two reference slots in
the keyframe interval. The x265 B pyramid needs at least two B slots.
Open GOPs start with an IDR and use CRA pictures at later boundaries.
Unsigned `ctts` v0 uses an edit to keep the first presentation at zero.

**For playback with libheif 1.23.7 and libde265 1.1.3**, keep
`b_pyramid: false` and use the default signed `ctts` v1 for loops.
In the [open GOP tests](docs/sequence-open-gop.zh-CN.md), Rust and FFmpeg
reproduced all 1,416 frames in 80 files. The upstream reader completed all
40 flat files and dropped 60 frames across the 40 B-pyramid files.
It also played the two v0 loop controls only once.

[Two-way libheif checks](docs/sequence-encode.zh-CN.md) cover 96 files,
including variable durations and loops. [Public re-encodes](docs/sequence-reencode.csv)
also reproduce 167 source frames losslessly. In a [separate test of B pictures
and covers](docs/sequence-composition.zh-CN.md), libheif read all 48 Rust files.
Six of the 48 files written by libheif 1.23.7 had duplicate composition
timestamps. Rust rejected those tracks and still read their primary images.

## Encode monochrome, planar YUV or lossless RGB8

Enable `encode` on either codec crate. Use an encoder build that supports the selected bit depth. Both codecs default to one thread. The `_with_threads` variants of the RGB8, lossless, native plane, wide decode, borrowed and reusable buffer APIs accept budgets of 1–64.

- `encode_planar(&image, mode)` takes a `PlanarImage` with full-range NCLX 1/13/6 and `Format::I400`, `I420`, `I422`, `I444` or their `p10` and `p12` variants. Supply tightly packed Y for monochrome, or Y, U and V in that order for color. Round subsampled dimensions up. Only 4:2:0 halves chroma height. Store 10- and 12-bit samples in the low bits of little-endian 16-bit words. Use `EncodeMode::Lossy(80)` to set a quality or `EncodeMode::Lossless` to preserve all input samples.
- `encode_lossless(rgb, width, height)` preserves interleaved RGB8 via full-resolution G, B and R planes with identity matrix NCLX 1/13/0. The original `encode` function still subsamples RGB8 at quality 100.

```rust
use heif_avif::{EncodeMode, Format, PlanarImage};
use heif_core::Nclx;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let image = PlanarImage {
        width: 64, height: 64, format: Format::I420p10,
        source_color: Nclx { primaries: 1, transfer: 13, matrix: 6, full_range: true },
        bytes: 512u16.to_le_bytes().repeat(64 * 64 + 2 * 32 * 32),
    };
    let avif = heif_avif::encode_planar(&image, EncodeMode::Lossless)?;
    assert_eq!(heif_avif::decode_planar(&avif)?.bytes, image.bytes);
    let rgb = vec![128; 64 * 64 * 3];
    let heic = heif_heic::encode_lossless(&rgb, 64, 64)?;
    assert_eq!(heif_heic::decode(&heic)?.rgb, rgb);
    Ok(())
}
```

### Reuse the same frame for HEIC input and output

For odd sizes, `heif_heic::encode_planar_in_place` can expand the packed input backwards into spare capacity. Use this when the encoder can consume the input. Supply full-range NCLX 1/13/6 and a two-byte-aligned allocation for 10- or 12-bit samples. Validation failures leave the image unchanged. Once validation succeeds the encoder clears the vector's length even on a codec error. It keeps the allocation for the next frame. Use `encode_planar` when you need the original samples.

```rust
use heif_core::Nclx;
use heif_heic::{EncodeMode, Format, PlanarImage, PlanarInfo};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (width, height, format) = (641, 361, Format::I444);
    let visible = PlanarInfo::required_bytes(width, height, format).ok_or("invalid size")?;
    let capacity = heif_heic::planar_input_capacity(width, height, format)?;
    let mut frame = PlanarImage {
        width, height, format,
        source_color: Nclx { primaries: 1, transfer: 13, matrix: 6, full_range: true },
        bytes: Vec::with_capacity(capacity),
    };
    // Fill only the visible rows. Leave room for the encoder to pad them.
    frame.bytes.resize(visible, 128);
    let file = heif_heic::encode_planar_in_place(&mut frame, EncodeMode::Lossless)?;
    assert!(frame.bytes.is_empty());
    frame.bytes.resize(visible, 0);
    let info = heif_heic::decode_planar_into(&file, &mut frame.bytes)?;
    assert_eq!(info.byte_len, visible);
    assert!(frame.bytes.iter().all(|&value| value == 128));
    Ok(())
}
```

## Benchmark upstream libheif on Linux

For the [HEIC performance comparison above](#heic-decode-performance), use the
[dedicated RGB8 benchmark](benchmarks/heic-public/README.md#reproduce-the-comparison).
It pins both HEVC decoders and measures total time and process RSS. The commands
below also cover AVIF, encoding and the separate core-only measurements.

From the repository root on Ubuntu 24.04, build the pinned release and run a quick check with a generated RGB image.

```sh
sudo apt-get install -y build-essential cmake pkg-config curl python3 \
  libx265-dev libde265-dev libaom-dev libdav1d-dev
benchmarks/libheif/build.sh
python3 benchmarks/libheif/run.py --synthetic 320x240 --warmup 0 --runs 1
```

For [public HEIC regression tests](docs/heic-public.zh-CN.md), build the
reference above, then run the following from the repository root. The
first run verifies each download against a pinned SHA-256. Omit
`--download` to run offline or use `--source libheif` to test only the
five inputs already included in the release. `--check` detects changes
to all 202 still-image outputs and five format and error controls.
All 101 stills match libheif at source depth and after depth conversion
with `AlphaPrecision::Libheif`.

```sh
bash benchmarks/heic-public/build.sh
python3 benchmarks/heic-public/replay.py --download --check
```

For a local directory containing both HEIC and AVIF files, run `python3 benchmarks/libheif/run.py --corpus /path/to/images`. Use `--case heic-decode` for a single operation. Use opaque still images within the format limits above. By default, each operation reports libheif self time, peak working heap and total peak heap. The [working heap comparison](docs/working-memory.zh-CN.md) excludes visible output pixels or the final encoded file while their storage is live. It counts padding, unused capacity and temporary copies. Native codec execution and private memory are excluded. Timing and heap accounting use separate processes. Results stay in `bench-results/`. CI uses generated images only. See the [benchmark guide](docs/benchmarks.zh-CN.md) for RGB inputs, measurement boundaries and the JSON fields.

For paired decode comparisons, select the decoder with `--case`. Omitting it preserves the original AVIF default. The controller verifies RGB8, visible native planes (Y8/Y10/Y12, I420/I010/I012, I422/I210/I212 or I444/I410/I412) and NCLX before measuring both implementations on the same compressed file. The reference and Rust worker must load the same codec version.

```sh
cargo build --release --locked -p heif-heic -p heif-avif --features bench --examples
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-decode --corpus /path/to/heic
python3 benchmarks/libheif/run.py --compare-rust --case avif-decode --corpus /path/to/avif
```

Run the [HEIC](docs/heic-encode.zh-CN.md) and [AVIF](docs/avif-encode.zh-CN.md) encode comparisons separately. Both check complete file identity and compare PSNR and SSIM in the original RGB or planar YUV sample domain. FFmpeg independently decodes the extracted HEVC stream or the AVIF file. Use x265 build 199 or newer for paired HEIC tests with either dimension below 64. Local RGB input accepts JPEG, PNG and PPM files.

```sh
sudo apt-get install -y python3-numpy python3-pil ffmpeg
cargo build --release --locked -p heif-avif -p heif-heic --features bench,encode --examples
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /path/to/rgb
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --synthetic 1920x1080
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --rgb-dir /path/to/rgb
python3 benchmarks/libheif/run.py --compare-rust --case heic-encode --rgb-dir /path/to/rgb --lossless
python3 benchmarks/libheif/run.py --compare-rust --case avif-encode --input-format yuv420p10le \
  --size 1920x1080 --raw-input /path/to/frame.yuv --lossless
```

Use `--planar` for a new packed output, `--planar-into` for a caller-provided output or `--borrowed` for the callback view together with `--compare-rust` and an explicit decode `--case`. All three compare to libheif's native strided planes. The callback benchmark measures access to the image without downstream processing. Its Rust heap metric excludes the native decoder's frame.

To repeat [P6 suite one](docs/p6.zh-CN.md), [suite two](docs/p6-depth.zh-CN.md), [suite three](docs/p6-planes.zh-CN.md), [suite four](docs/p6-encode.zh-CN.md), [suite five](docs/p6-native.zh-CN.md), [suite six](docs/p6-buffers.zh-CN.md), [suite seven](docs/p6-12bit.zh-CN.md) or [suites eight and nine](docs/p6-encode12-wide.zh-CN.md), build both sets of workers above. Suites two through six need a 10-bit capable x265 build. Suite seven generates 12-bit fixtures with x265 and FFmpeg’s libaom AV1 encoder, and requires 12-bit support in both decoders. Choose an available logical CPU and fresh output directories. All suites use generated images.

```sh
taskset -c 1 python3 benchmarks/libheif/p6.py --output bench-results/p6
taskset -c 1 python3 benchmarks/libheif/p6.py --suite second --tail-runs 101 --output bench-results/p6-depth
taskset -c 1 python3 benchmarks/libheif/p6.py --suite third --output bench-results/p6-planes
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fourth --output bench-results/p6-encode
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fifth-encode --output bench-results/p6-native
taskset -c 1 python3 benchmarks/libheif/p6.py --suite fifth-decode --output bench-results/p6-heic444
taskset -c 1 python3 benchmarks/libheif/p6.py --suite sixth-encode --output bench-results/p6-in-place
taskset -c 1 python3 benchmarks/libheif/p6.py --suite sixth-decode --output bench-results/p6-planar-into
taskset -c 1 python3 benchmarks/libheif/p6.py --suite seventh-decode --output bench-results/p6-12bit
taskset -c 1 python3 benchmarks/libheif/p6.py --suite eighth-encode --output bench-results/p6-encode12
taskset -c 1 python3 benchmarks/libheif/p6.py --suite ninth-decode --output bench-results/p6-wide
```

Suite five checks native 8/10-bit monochrome, 4:2:2 and 4:4:4 encoding at quality 80 and in lossless mode. It times HEIC 4:4:4 decoding separately. At low quality, libde265 and FFmpeg can disagree on chroma for identical HEIC 4:4:4 files. The paired benchmark stops on any such mismatch.

Suite six compares read-only and in-place HEIC input on odd-sized images, and newly allocated and reusable packed output for HEIC and AVIF. `--in-place` requires native HEIC input. The Rust worker provisions and touches the caller's buffer before timing the core. Each trial reports its capacity and setup cost separately. A zero core heap figure still requires memory for the caller's buffer and the decoder frame.

Suite seven covers 12-bit HEIC and AVIF decoding. It measures RGB8, allocated planes, caller-provided planes and borrowed rows separately. The second batch reverses the four output modes per input. Use `--cpus 1,2,3,4` in place of `taskset` to distribute different inputs across available logical CPUs while keeping all variants of one file on the same CPU.

Suite eight compares 12-bit native encoding at Q80 and lossless, including the HEIC in-place path. Suite nine compares wide RGB and opaque RGBA outputs in both byte orders. Both suites need 12-bit capable backends.

For in-memory collection indexing, run `python3 benchmarks/libheif/index.py --output target/index-results` after building the reference and release examples. Optionally pin one logical CPU with `--cpu`. This checks the primary ID, top-level IDs and per-image relationship counts before reporting the latency and peak live heap of the queries. The timing excludes image encoding and decoding.

For transparent pictures, use `--compare-rust` with one `--case` and either `--rgba` or `--alpha-plane yuv420p10le`. The [P7 suite](benchmarks/libheif/p7.py) measures both codecs and reports owned, reusable and borrowed native outputs separately. Use `--owned-alpha-only` for the [high-depth owned output benchmarks](docs/owned-alpha.zh-CN.md), then repeat with `--hd` for 1080p. The [full transparent image report](docs/alpha-full.zh-CN.md) covers both suites without output filters.

Use `--end-to-end` for a wall-time and RSS diagnostic, or `--compare-codecs` for a [direct codec comparison](docs/codecs.zh-CN.md). Neither diagnostic sets performance targets.

## Direction

- Keep container parsing, item references, pixel layout, transforms, scheduling and serialization in Rust. Isolate native codec adapters from the safe core.
- Start with HEIC via libde265 and x265, and AVIF via dav1d and libaom. Version, configuration, output quality and CPU budget must match the reference when comparing implementations.
- Evaluate HEIC and AVIF decoding separately. Target **at least 2.0× speedup and 30% lower peak memory**. Core measurements exclude native codec time and subtract final output bytes from the working heap on both sides. End-to-end HEIC RGB8 and HDR tests measure time to complete output and peak process RSS including codecs, input and output.
- Check encoding for interoperability, image quality and file size. Encoding speed and memory are tracked separately without a pass threshold.

## 中文入门

[下载 v0.1.0 Linux SDK](https://github.com/lgdu/libheif-rs/releases/tag/v0.1.0) 支持 Ubuntu 24.04 x86-64 和 ARM64。HEIC 默认使用随包的 **libde265-rs v0.1.2**，C 接口的解码器 ID 仍为 `libde265`。安装 `libx265-199 libdav1d7 libaom3 binutils` 后，完整解压并在 SDK 目录执行 `bash verify-sdk.sh`，核对文件和实际加载路径。建议按应用单独使用。直接从源码运行 Cargo 或 CMake 时，仍可通过 pkg-config 选用原版 libde265。[示例与重建说明](tools/release/README.md)。

[C 和 C++ 客户端对照](docs/c-catalog.csv)覆盖缩略图、辅助图、深度图、Grid、ICC/NCLX、属性与元数据枚举。[增益图测试](docs/c-gain-cases.csv)通过项目引用分别解码底图和增益图。

[静图读写 C 接口](docs/c-api.zh-CN.md)可用原版 libheif 1.23.7 的头文件编译客户端。Linux x86-64 与 ARM64 均已导出 466 / 466 个公开符号，支持从文件、复制或借用内存和 [v1/v2 回调流](docs/c-stream.csv)读取 HEIC、AVIF，交付 8/10/12 位原生 YUV 和单色平面、RGB8/RGBA8、大小端宽字 RGB(A)。[357 份样本对照](docs/c-planes.csv)逐通道比较可见像素。另有 [资源限制](docs/c-limits.csv)、[解码警告](docs/c-warnings.csv)和 [Grid 回调及取消](docs/c-progress.csv)对照。[原版 C 和 C++ 客户端](docs/c-encode.csv)还可创建并填充图像，选择 x265 或 libaom、设置参数并写出 HEIC 和 AVIF 文件或回调流。另见[公开样本重编码对照](docs/c-encode-public.csv)。[32 组双向互读](docs/c-author.csv)覆盖缩略图、辅助图、深度图、Exif、XMP、通用元数据和属性关联写入，详见[差异说明](docs/c-api.zh-CN.md)。[派生图互读](docs/c-derived.csv)覆盖整张和逐块 Grid、叠加图、身份派生图及增益图封装。[区域操作](docs/c-areas.csv)覆盖 14 种布局，[显示属性与品牌写入](docs/c-display.csv)对照 HEIC 和 AVIF 两种格式。[动画对照](docs/c-sequences-public.csv)逐帧核对 24 帧 HEIC 和 95 帧 AVIF。[插件互读](docs/c-plugins.csv)覆盖原版 libaom 插件。[P13 发布复核](docs/p13-final.zh-CN.md)补上了[最后 209 项对照](docs/p13-final-review.csv)。466 项均在各自行内范围通过验证，仍有[配置、工具与测试差距](docs/p13-outstanding.csv)，请勿全局替换系统库。

[P18 验收](docs/p18.zh-CN.md)补齐上游 210 个分支的验证，新增统一颜色转换、独立透明网格、异步 Alpha 动画和断网重建。自持双平台上，HEIC 搭配 libde265-rs 同时达标 36/36，固定原版 libde265 为 0/36，AVIF 为 1/16。详见[逐项解码对照](docs/p18/decode.csv)和[96 项剩余功能边界](docs/p18/gaps.csv)。

[P16 验收](docs/p16.zh-CN.md)复测了 ImageMagick 与 libvips 各 357 个输入，修复每个应用各 34 项读取差异。546 个活跃用例都有对应的 Rust 测试。两台自持机上，HEIC 搭配 libde265-rs 有 36/36 项同时达到两倍速度与峰值降低 30% 的目标。两端都使用原版 libde265 时为 0/36，AVIF 使用 dav1d 时为 1/16。[分组与逐项结果](docs/p16/decode-summary.csv)。

[P15 验收](docs/p15.zh-CN.md)覆盖原版 303 个可直接对照的活跃用例，双方全部通过，其中 25 例使用可选插件。243 个依赖内部 C++ 类的用例已有对应 Rust 测试。两台自持机的 [RGB8 主图解码](docs/p15/decode-summary.csv)中，HEIC 搭配 libde265-rs v0.1.2 有 36/36 项同时达到两倍速度和峰值内存降低 30%。保留原版 libde265 时为 0/36。AVIF 使用相同 dav1d，速度达标 1/16，峰值达标 16/16。

[P14 收尾验收](docs/p14.zh-CN.md)已复核 Linux 双架构的 357 份输入、119 帧动画和 58 组编码。原版 303 个直接对照用例中，205 例双方通过、98 例仍有差异。新增[窗口解码](docs/p141e.zh-CN.md)、[音频预卷](docs/p141-fragments.zh-CN.md)、[采集坐标转换](docs/p141-capture.zh-CN.md)和[三平台构建验证](docs/p143-portable.zh-CN.md)。[两台自持机复测](docs/p14/decode-summary.csv)中，HEIC 搭配 libde265-rs 有 35/36 项同时达标，AVIF 有 1/16 项同时达标。

[P14.1 有界输入与独立 Alpha](docs/p141d.zh-CN.md)新增 `FragmentWindow`。取完当前分片的包即可回收输入空间，调用方可保存分片边界并重新定位数据源。106,560 帧的多描述 HEVC 压力测试中，最多保留 39,021 字节输入。此数字只统计压缩输入，完整索引和 C 客户端的进程峰值见[分项实测](docs/p141d/window.csv)。外部 HEVC 和 AV1 编码器可以分别排空颜色和透明轨。

[P14.1 增量读包与同步分片](docs/p141c.zh-CN.md)支持按字节追加、截断后补齐，以及在主图、透明和深度轨的共同同步点切片。两份公开动画按时间和按同步点重封装后，各有 119 帧与原版读取源文件的像素、时长一致。`FragmentReader` 保留全部输入，需要调用方设置字节上限。

[P14.1 插件与采集参数](docs/p141b.zh-CN.md)支持 HEIC、AVIF 序列插件延迟输出和排空。静图重新编码时，显式开启 `libheif-rs:preserve-capture` 可在 HEIC、AVIF 和 `unci` 之间迁移相机参数与传感器表。原版 libheif 在压缩图上可以枚举这些属性，传感器专用接口仍返回空。

[P14.1 分片序列与音轨](docs/p141.zh-CN.md)支持完整分片文件和 PCM、AAC、Opus 封装。与原版使用同一 C 客户端时，10 万帧 AV1 和 30 万个元数据样本的全量读包峰值分别降低 60.7% 和 76.9%。[这组数据](docs/p141/long.csv)来自本地 x86-64，仅测容器和读包。

[P14.0 双平台复测](docs/p140.zh-CN.md)沿用上轮 10 张 HEIC 和 4 张 AVIF。HEIC 搭配 libde265-rs 有 36/36 项同时达标，保留原版 libde265 为 0/36 项。AVIF 的速度达标 1/16，峰值达标 16/16，两项同时达标 1/16。[单核分段记录](docs/p140/stages.csv)列出 dav1d、像素处理和其他耗时。下方保留早期批次结果。

<!-- heic-zh:start -->
**6 张 HEIC 网格图双核解码** · libheif-rs + libde265-rs v0.1.2

- **ARM64** 速度为基线的 3.50 倍，峰值 RSS 下降 35.1%。
- **x86-64** 速度为基线的 3.43 倍，峰值 RSS 下降 32.4%。
<!-- heic-zh:end -->

[HEIC 解码实测](#heic-decode-performance)以 libheif 1.23.7 + libde265 1.1.3 为基线，分别比较保留原版解码器和换用 libde265-rs 的效果。计时从内存中的完整文件开始，到 RGB8 主图可用为止。峰值 RSS 包含输入、解码器与完整输出。各组汇总取逐图比值的几何平均。

上图所用的早期批次中，使用 libde265-rs 后，ARM64 有 14/14 项、x86-64 有 13/14 项同时达到 2× 加速及峰值 RSS 下降 30% 的目标。保留原版 libde265 时，没有一项同时达标。x86-64 的 6 张网格图在固定解码器的单核对照中，HEVC 调用外的耗时下降了 93.7%。

[x86-64 瓶颈分析与逐图耗时分解](docs/heic-rgb8-x86.zh-CN.md) · [双平台达标情况和复跑方法](benchmarks/heic-public/README.md)

[异位深 Alpha 和预乘转换](docs/alpha-depth.zh-CN.md)说明交错输出的默认保真策略、原版兼容模式和预乘 HDR 的参考验证。

[多层辅助图和跨色域合成](docs/auxiliary-graphs.zh-CN.md)给出 Grid 和 iden 直接封装到叠加图的示例，说明独立 Alpha 和增益图的多层结构、有序裁剪及线性 RGBA16 输出。

[方向与多层派生图](docs/direction-derived.zh-CN.md)包含独立 HEIC 和 AVIF 的 Exif 方向写入、按顺序裁剪、嵌套主图上的独立 Alpha 与 ISO 增益图，以及二至三层叠加图。

[HEIC 与 AVIF 叠加图](docs/overlay.zh-CN.md)支持带符号偏移、重复放置、图层裁边和透明合成。`mux_overlay` 可以直接封装已有压缩数据。默认输出与原版一致的实色画布，`OverlayDecoder::compose` 保留透明度。参见 [144 份双向对照结果](docs/overlay.csv)。

[多层网格与身份派生图](docs/grid-derived.zh-CN.md)给出 HEIC 和 AVIF 按层读取、封装与变换的示例，以及 [84 组原版对照结果](docs/grid-derived.csv)。

[通用网格与随机访问](docs/grid.zh-CN.md)记录 HEIC、AVIF 双向回读与 11 份官方网格的逐块结果。[纯色与棋盘格合成](docs/background.zh-CN.md)对照原版 RGB 运算和公开解码路径。

[透明 HDR 与预乘增益图](docs/gain-alpha.zh-CN.md)说明两种格式的 ISO 编码、HEIC 的 Apple 与 ISO 解码、原版对照和 libavif 的同位深限制。

[公开 HEIC 回归](docs/heic-public.zh-CN.md)收录 6 个来源的 106 份输入。101 份静图的 8 位和宽通道输出共 202 项均与原版逐字节一致，透明图使用原版兼容策略。另有 5 个序列、格式和异常输入对照。与手机实拍分开统计。

[P10 全阶段回归](docs/p10-regression.zh-CN.md)复跑了 106 条 HEIC 集合路径和 251 条官方 AVIF 路径，未发现新增回归。[50 张结果表](docs/p10-regression.csv)保留了原版在 B 帧、编辑列表和透明轨上的已知差异。原版 64 个关联用例中 62 个通过、2 个跳过。

[P11.10 上游测试复核](docs/codec-tests.zh-CN.md)补齐 FFmpeg 位深、流内尺寸检查、JPEG 2000、HTJ2K 和 AVC。P11 的 211 个根用例和 81 条分支均有 Rust 验证。[12 对静图](docs/codec-cross-read.csv)的压缩数据和有效像素逐字节一致。16 位支持限 JPEG 2000 原生静图接口。各后端的功能限制见[兼容性矩阵](docs/compatibility.zh-CN.md)。

[P11.11–12 后端参数](docs/backend-parameters.zh-CN.md)对照 libheif 1.23.7 的 68 个配置项，49 项已验证，18 项部分实现，1 项上游停用。三种构建共 445 次双边参数读写一致。[AV1 实编码](docs/av1-encoded-parameters.csv) 23 组码流和像素一致。SVT-AV1 4.3 验证了逐像素无损。两种 VVC 编码器的无损请求仍需区分实际效果。

编码前的 4:2:0 ↔ 4:2:2 转换默认匹配原版，调用 `set_only_use_preferred_chroma_algorithm(true)` 可保留 Y 平面。[338 组对照](docs/encoder-chroma.csv)中 296 组码流和像素一致，另 42 组补全原版遗漏的右下角色度。[x264](docs/x264-parameters.csv) 限逐行输出。[17 个构建开关](docs/backend-builds.csv)列明默认值、依赖与装载差异。

[P11.8 浏览器 HEIC 解码](docs/webcodecs.zh-CN.md)通过 WebAssembly 解析主图和动画。Firefox 153 开启 H.265 后，三种加速偏好各解出 56 帧。[公开集](docs/web-public.csv)有 48 份能解封装，[实际出帧](docs/web-playback.csv)的 39 份静图与上游插件 JS 输出一致，动画完整输出 24 帧。另有 8 份单色图通过查询后解码失败。本机默认 Firefox 和 Chromium 不支持 HEVC。

[P11.7 可选编码器](docs/alt-encoders.zh-CN.md)接入 AVIF 的 rav1e、SVT-AV1 和 HEIC 的 Kvazaar。[122 份文件](docs/alt-interop.csv)双向互读，698 帧的原生像素与时长一致，1,280 次跳转通过。另列[画质和大小](docs/alt-encoding.csv)与[无损请求](docs/alt-lossless.csv)差异。

[P11.6 VVC](docs/vvc.zh-CN.md)接入 vvdec、FFmpeg 解码与 VVenC、uvg266 编码。[86 组互读](docs/vvc-interop.csv)覆盖 480 帧和 880 次跳转。[变速重排](docs/vvc-reorder.csv)和[无损请求](docs/vvc-lossless.csv)差异单列。[32 线程测试](docs/vvc-latency.csv)逐帧核对延迟输出和结束状态。

[P11.5 AVC](docs/avc.zh-CN.md)支持静图、动画和混合轨切换。[53 组编码](docs/avc-encoding.csv)的 VCL 切片一致，[124 组互读](docs/avc-interop.csv)的有效像素和时长一致。[重排专项](docs/avc-reorder.csv)单列原版变时长写入和 OpenH264 像素偏差。

[P11.4 JPEG 2000 与 HTJ2K](docs/jpeg2000.zh-CN.md)支持静图、动画和混合轨切换。[144 组编码](docs/j2k-encoding.csv)压缩数据与原版逐字节一致。默认解码使用 OpenJPEG。[互读表](docs/j2k-interop.csv)单列 FFmpeg 的可逆 HTJ2K 重建差异以及原版需拆帧验证的情况。

[P11.3 非压缩静图与动画](docs/uncompressed.zh-CN.md)支持 `unci`、`uncv` 和原生多分量读写。[互读结果](docs/uncompressed-interop.csv)覆盖五种交错、Bayer 滤色阵列、分块压缩、变尺寸、循环与跳转。[P11.9](docs/uncompressed-suites.csv) 补齐 34 个目标的 147 个上游根用例及 62 条分支。原版无损读回 [26 组 Rust 编码](docs/uncompressed-inputs.csv)，其中 4 组高位深大端 RGB 在原版编码时像素发生变化。

[P11.2 JPEG 静图与动画](docs/jpeg.zh-CN.md)支持 libjpeg-turbo 编解码和 FFmpeg 解码。与原版核对灰度及彩色平面、帧时长、跨尺寸切换、HEVC 重排切换到 JPEG 和单包无输出上限。

[P11.0–1 解码器选择](docs/decoder-backends.zh-CN.md)接入 libaom 的 AVIF 解码和 FFmpeg 的 HEIC、AVIF 解码。原版扩展构建已通过此前跳过的 FFmpeg 排空测试。114 组插件对照和 46 组公开动画回放均符合预期。[静图差异](docs/decoder-differences.csv)涉及 12 条 AVIF 路径。[P11 清单](docs/p11-plan.zh-CN.md)的 25 个组合均已部分接入，尚未完成全部参数和平台验证。

[序列配置与原版测试](docs/sequence-options.zh-CN.md)覆盖 v1–v3 的 8 个字段。30 组版本复制与原版一致。156 份常规文件的两端读取结果一致，写入端在有限范围、最近邻下采样和部分 HEIC 同步点上有差异。另测的 6 份 HEIC 重排变帧率文件单独列出。

[HEIC 和 AVIF 动画编码](docs/sequence-encode.zh-CN.md)支持变帧时长、独立 Alpha、全帧内或低延迟帧间编码与循环。[B 帧与独立封面](docs/sequence-composition.zh-CN.md)新增 96 份互读测试。原版完整读出 Rust 的 48 份动画，反向 42 份一致，6 份原版 HEIC 存在重复显示时间。84 份封面全部一致。3 段公开动画的 167 帧加封面后无损重编码，两端逐帧读回均与原始记录一致。[Rust 示例](#encode-a-heic-or-avif-animation)使用 `encode` 特性。

[文本、TAI、GIMI、OMAF 与逐样本附加信息](docs/annotations.zh-CN.md)支持静图注释、投影和按物理样本读写的时间戳及内容 ID。40 份 HEIC / AVIF 文件由 Rust 和原版分别读回，包含 4 份 Rust 交错写入的动画。

[压缩与派生蒙版、压缩文本和动画注释更新](docs/annotation-updates.zh-CN.md)支持跨 HEIC 和 AVIF 导入蒙版，按 ID 修改图注和逐样本信息。12 份公开动画的 460 个物理样本与时间均保持一致。

[区域与蒙版](docs/regions.zh-CN.md)覆盖五种几何、二值内联及引用蒙版。按像素映射坐标，也可选择 libheif 1.23.7 兼容计算。

[多张静图与动画共存、深度标定和距离换算](docs/sequence-depth.zh-CN.md)覆盖 144 份双向互读文件。两端核对 432 张可见静图、288 张深度图和 864 帧动画。另用独立公式验证 2,160 个采样点。原版可读取动画标定的原始字节，载荷解释为本项目扩展。

[AV1 独立重排、倒放与跨编码切换](docs/sequence-dynamic.zh-CN.md)覆盖 126 份文件。`heif_sequence::SequenceDecoder` 可在独立同步点切换 AV1 和 HEVC，按当前样本的原生尺寸交付画面。FFmpeg 7.1.5 会跳过同轨中间的异编码段。

[外部播放对照](docs/sequence-players.zh-CN.md)覆盖 12 份公开动画和 28 份双轨重封装。FFplay 7.1.5 只播首轮，GStreamer 1.26.2 `playbin` 在这组文件中只播放 `vide`。显式写入两轮各 6 帧后，两个播放器都交付了 12 帧颜色。原版 libheif 1.23.7 对这组 `vide` 未返回 Alpha。Rust 默认拒读 1 份缺少辅助轨类型的旧式 AVIF。

对[旧式 AVIF 透明动画](docs/sequence-legacy-alpha.zh-CN.md)，可显式调用 `heif_avif::SequenceDecoder::with_legacy_alpha(&file, Default::default())`。两条 `pict` 轨的首样本必须分别与主图和明确标为 Alpha 的辅助图共享文件范围，仅有单色轨不足以判定透明度。Chromium 样本的 5 帧 Alpha 与 libavif 和 Chromium 一致，原版仅返回颜色。

[导出到外部播放器](docs/sequence-export.zh-CN.md)可在 HEIC 或 AVIF 轨道上调用 `track.export_for_player(Default::default())`，默认复制压缩样本并把有限循环展开为单轮 `pict`。面向 GStreamer `playbin` 可设 `PlayerExportOptions.handler` 为 `VisualHandler::Video`。无限循环必须指定播放上限。含空白或前导的剪辑需显式启用 `allow_edits`。播放器忽略编辑时可能显示隐藏帧。启用 `encode` 后，可用 `SequenceEncoder::export_lossless_for_player` 只写连续可见帧，保留原生 Alpha，文件可能明显增大。

[联合导出](docs/sequence-joint.zh-CN.md)还能保留深度、固定标定和本地 `mp4a` 音轨。音频按独立时钟播放一次。HEVC 的 B 帧保留解码顺序，独立 AV1 关键帧可按显示顺序重排，全程无需重编码。`heif_sequence::SequenceDecoder::into_rgba8` 自动合成直通 Alpha。播放器忽略辅助轨时，可用 [alpha_playback 示例](crates/heif-sequence/examples/alpha_playback.rs)调用 FFmpeg 生成只含画面的 PNG/MOV 或 APNG 预览。

[跨样本瓦片和变尺寸重排](docs/sequence-remux.zh-CN.md)可直接重封装。HEVC 非输出样本仍会参与预测。对忽略非输出标记的播放器，连续的画面及 Alpha 轨可用 `export_lossless_for_player` 只写可见帧，并保留每段原生尺寸。[逐文件结果](docs/sequence-remux.csv)

[音频剪辑与变帧率](docs/sequence-audio.zh-CN.md)支持编码器延迟、空白段、多个 `mp4a` 样本描述和变帧率预览。`SequenceMuxer::copy_audio_clip` 按已有播放时间截取音频，再导出时需启用 `allow_edits`。文件仍保留选区外的音频数据。解码器返回完整 PCM 时，可用 `SequenceMovie::audio_windows` 提取实际应播放的采样区间。

[HEIC 与 AVIF 多轨读写](docs/sequence-tracks.zh-CN.md)支持按 ID 选择图像序列或视频轨，查询和写入引用，读写带独立时钟的 URI 元数据。48 份双向互读和 6 份 FFmpeg 重封装共核对 504 帧、144 个元数据样本和 2,016 次定位。

[HEIC 与 AVIF 播放时间轴](docs/sequence-timeline.zh-CN.md)支持非整数媒体刻度、正向变速、定格、不完整末轮和同尺寸多样本描述切换。144 份文件的原始样本均与 libheif 和 FFmpeg 对照一致。两者直接播放复杂编辑时均有差异。换算帧时间请使用 `decoder.timescale()`。

[HEIC 和 AVIF 动画封面与辅助轨](docs/sequence-auxiliary.zh-CN.md)支持透明及派生图封面、预乘标记和独立深度轨。160 份直接互读文件的封面、1,440 帧像素和时长两端一致。原版读取预乘动画需查询 `prem` 轨道引用，直接写深度轨受公开 API 限制。

[HEIC 开放 GOP、分层 B 帧与 `ctts` v0](docs/sequence-open-gop.zh-CN.md)覆盖 80 份文件。Rust 和 FFmpeg 的 1,416 帧完整一致。原版读完 40 份非分层文件，读取 40 份分层文件时共缺 60 帧。面向 libheif 1.23.7 播放时建议关闭 B 金字塔，循环动画保留默认的 `ctts` v1。

[HEIC 动画逐帧对照](docs/heic-sequence.zh-CN.md)单独验证公开样本的 24 帧。Rust、libheif 和 FFmpeg 的压缩样本、帧时长和原生 YUV 均一致。[HEIC 随机跳转](docs/heic-seek.zh-CN.md)覆盖 8 份公开动画的 550 个位置，另用 3 份自制流核对颜色、Alpha、深度的共同起点与异常回退。

[HEIC 显示顺序与 B 帧](docs/heic-reorder.zh-CN.md)覆盖 2 份公开动画和 8 组合成流。118 个显示位置共 708 次跳转，均从目标帧核对到片尾。原版能交付的 108 个对应画面像素一致，另 10 个位置通过无损源平面和 FFmpeg 验证。

[AVIF 动画逐帧对照](docs/avif-sequence.zh-CN.md)覆盖 11 条动画路径的 314 帧，含 Alpha、深度、循环和跨样本图块。[随机跳转对照](docs/avif-seek.csv)另验帧号、时间戳、跨轨同步和异常回退。[编辑列表](docs/avif-edits.csv)覆盖裁剪、重排、空白和重复选段。[延迟回放](docs/avif-delay.csv)核对帧并行和末帧排空。[AVIF 官方样本回归](docs/avif-alpha.zh-CN.md)记录了 251 条样本路径的主图对照和 4 份透明 HDR 的兼容处理。[AVIF HDR 双平台复测](docs/avif-hdr.zh-CN.md)列出 68 项整体解码结果和 28 项单核分段计时。可在本地[生成交互报告](benchmarks/avif-gain/README.md#view-the-published-results-offline)。

Rust 已实现主图定位、连续码流借用、分段数据拼接，以及 [HEIC 解码](docs/heic-decode.zh-CN.md)、[AVIF 解码](docs/avif-decode.zh-CN.md)、[HEIC 编码](docs/heic-encode.zh-CN.md)和 [AVIF 编码](docs/avif-encode.zh-CN.md)。[P6 第一批](docs/p6.zh-CN.md)新增 AVIF 10 位 4:2:0 和 8 位 4:4:4 解码、原生平面输出及 HEIC 小图对齐。[第二批](docs/p6-depth.zh-CN.md)支持 HEIC 10 位 4:2:0 和 AVIF 10 位 4:4:4，另测 AVIF 8 位 4:4:4 噪声图的尾延迟。[第三批](docs/p6-planes.zh-CN.md)新增两种格式的单色与 4:2:2 解码，分别测试连续平面和借用视图。[第四批](docs/p6-encode.zh-CN.md)新增两种格式的 10 位 4:2:0 编码、原生平面及 RGB8 无损编码和 HEIC 4:4:4 解码。[第五批](docs/p6-native.zh-CN.md)新增 8/10 位单色、4:2:2 和原生 YUV 4:4:4 有损及无损编码，单独测量 HEIC 4:4:4 解码。[第六批](docs/p6-buffers.zh-CN.md)支持 HEIC 原地补边编码和两种格式的预分配连续平面解码，单列调用方缓冲区成本。[第七批](docs/p6-12bit.zh-CN.md)支持 HEIC 和 AVIF 的 12 位解码，分别测量 RGB8、独立平面、复用平面与借用行。[第八、九批](docs/p6-encode12-wide.zh-CN.md)验证 12 位编码和宽通道解码。[像素操作和 P7](docs/p6-pixels-p7.zh-CN.md)支持重采样、缩放、行步长、双图集合、缩略图和带 Alpha 的 RGBA8。[P7 第二批](docs/p7-alpha.zh-CN.md)新增高位深 Alpha、独立质量、宽 RGBA 和双缓冲复用，分开测量透明图的编解码性能。[P7 第三批](docs/p7-collections.zh-CN.md)支持把多张同布局的标准独立单图合并为集合并指定主图。[P7 第四批](docs/p7-relationships.zh-CN.md)支持混合采样和位深，追加、替换图片，编辑多缩略图、Alpha 和深度图关系，按 ID 解码并过滤辅助图。集合索引 16 项全部达到双目标。优化[高位深独立平面解码](docs/owned-alpha.zh-CN.md)后，按[排除最终输出的工作峰值](docs/working-memory.zh-CN.md)进行[透明图全量复测](docs/alpha-full.zh-CN.md)。136 项内存全部达标，132 项同时达到耗时目标，剩余 4 项均为 HEIC 10 位复用平面解码。另测的 10 项 RGB8 全部达到双目标。

原版 libheif 的四项[核心基准](docs/core-baseline.zh-CN.md)仍可独立运行。解码目标为至少加速 2 倍、峰值内存降低 30%。核心基准扣除最终输出，[AVIF 增益图与 HDR 合成](docs/avif-gain.zh-CN.md)等整栈基准计入解码器与完整输出。编码只验收互操作性、画质和文件大小。真实图片和测量日志请勿提交。

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) for local checks and sample handling. The source is licensed under the [GNU Lesser General Public License, version 3 or later](LICENSE) (`LGPL-3.0-or-later`), which incorporates the [GNU GPL v3](COPYING). Native codec libraries and third-party data have their own terms. The optional HEIC encoder links to x265. Review the [x265 license](https://www.videolan.org/developers/x265.html) and applicable HEVC patent requirements before distributing binaries.
