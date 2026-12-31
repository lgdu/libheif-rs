# Compatibility and verification

[Guide](README.md) · [Project home](../../README.md)

## Testing the 0.3.0 candidate

The [upgrade guide](../upgrading-0.3.md) covers two new Rust struct fields,
C reader lifetimes and mobile cancellation. The [P23 comparison](../p23.zh-CN.md)
replayed the [same public corpus](../p23/public.csv) against libheif 1.23.7
on Linux x86-64 and ARM64. Each host matched 350 primary images and 119 animation
frames. Six files produced no primary image in either library. Rust also decoded
the requested operating point of `quebec_3layer_op2.avif`.

The [feature audit](../feature-audit.zh-CN.md) and its [CSV](../feature-audit.csv)
separate implementation from verification for 145 fixed behaviors. Each ID links
a pass condition to code and test evidence. A limitation of the reference library,
a codec difference and a pending hardware test can apply to the same behavior.
The [P23 review](../p23/review.csv) retains its original 96 entries for comparison.
See the [tested libraries](../p23/sdks.csv) for codec dependencies.
[Android and iOS](../p23/mobile.csv) coverage includes cancellation, cold starts
and restored previews in the emulators and simulators. Device targets were
compiled and linked. Physical devices and display luminance remain untested.

## C and C++ SDKs

The [v0.2.0 release](https://github.com/lgdu/libheif-rs/releases/tag/v0.2.0)
includes shared and static libraries for Ubuntu 24.04 x86-64 and ARM64,
macOS ARM64 and Windows x86-64 (MinGW UCRT64). The [native checks](../../.github/workflows/p15-native.yml)
exercise both linkage modes on macOS and Windows, including the macOS framework
and the Windows DLL import library.

On each Linux architecture the [release checks](../../.github/workflows/release-sdk.yml)
run upstream clients against the unpacked SDK. Of 357 public
images, 350 decoded with identical pixels and compared metadata, six were
rejected by both libraries and one AVIF decoded only with Rust. The SDK is
intended for application-local use. Check the [release limitations](../p19/gaps.csv)
for v0.2.0 and the [current review](../feature-audit.zh-CN.md) for the candidate.

## Rust crates and codecs

- `heif-core` indexes still images and animation tracks and edits mixed-layout collections, thumbnails, alpha and depth references.
- `heif-heic` uses the libde265 ABI and `heif-avif` uses dav1d. Through `heif-pixels`, both decode 8-, 10- and 12-bit monochrome, 4:2:0, 4:2:2 and 4:4:4 images to RGB8, wide RGB(A) or native planes, including images with alpha.
- [`heif-jpeg`](../jpeg.zh-CN.md) reads and writes JPEG items and Motion JPEG tracks with libjpeg-turbo. Enable `ffmpeg` for optional MJPEG decoding and `heif-sequence/jpeg` for playback across HEVC and JPEG descriptions.
- [`heif-j2k`](../jpeg2000.zh-CN.md) handles JPEG 2000 and HTJ2K items and tracks. OpenJPEG is the default decoder. Enable `openjph` for HT encoding, `ffmpeg` for software decoding and `heif-sequence/j2k` for playback. Reversible HT output from FFmpeg is checked against OpenJPEG before delivery.
- [`heif-avc`](../avc.zh-CN.md) reads AVC stills and tracks. OpenH264 is enabled by default for 8-bit grey and 4:2:0. Enable `ffmpeg` for 10-bit, other chroma formats and verification of reordered OpenH264 frames. Enable `x264` for encoding and `heif-sequence/avc` for mixed tracks.
- [`heif-vvc`](../vvc.zh-CN.md) reads VVC (H.266) items and tracks with `vvdec` or `ffmpeg`. Choose `vvenc` or `uvg266` for encoding. Each backend is opt-in. For mixed tracks enable `heif-sequence/vvdec` or both `heif-sequence/vvc` and `heif-sequence/ffmpeg`.
- [`heif_core::uncompressed`](../uncompressed.zh-CN.md) reads and writes `unci` images and `uncv` tracks. Native planes retain mixed precision and repeated channels. The optional `heif-core/compression` feature adds Deflate, zlib and Brotli for still images.
- The optional `encode` feature enables x265 for HEIC and libaom for AVIF. [Additional planar encoders](images.md#choose-a-planar-encoder) include Kvazaar, rav1e and SVT-AV1.

## API coverage

This project is independent of the [libheif-rs bindings on crates.io](https://crates.io/crates/libheif-rs).
The crates are unpublished and implement a subset of the upstream behavior.
On Linux x86-64 and ARM64, [`heif-capi`](../c-api.zh-CN.md) exports all 466 public symbols
of the libheif 1.23.7 reference build. [Behavioral coverage](../compatibility/api.csv)
is scoped per function for all 466. The [final Linux review](../p13-final.zh-CN.md) adds
[209 C and C++ comparisons](../p13-final-review.csv) to the preceding 257.
In the [P18 upstream comparison](../p18.zh-CN.md), the same test programs
passed [303/303 active cases](../p15/cases.csv) with each provider, including
25 cases run with optional plugins. Another 243 cases depend on internal C++
classes and have separate Rust tests. Upstream disables two cases.
[All 546 active cases](../p162-ports.zh-CN.md) have named Rust tests.
The [branch review](../p181-color.zh-CN.md) covers all 210 branches.
[Color conversion on main](../p191-color.zh-CN.md) supports all 25,976 successful
state pairs without SharpYUV and 27,488 with it. By default, adding opaque
alpha preserves the existing color planes. Use `ColorState::convert_libheif`
to reproduce the upstream round trip through RGB. Compiler-default ARM64
rounding is tracked separately for 12-bit gradients. The [P20 comparison](../p20.zh-CN.md)
adds 10-bit samples, odd and single-pixel dimensions, 36 transparent AVIF grids
and the shared and static C providers. The main branch uses sharpyuv-rs by
default. The PNG, TIFF and Exif fixture readers now
run independently of the upstream import tools. One test uses the C++ wrapper.
[ImageMagick and libvips](../p161.zh-CN.md) each read every file that worked with upstream
in a panel of 357 public inputs, with matching output bytes.
The four [experimental image functions](../p162-layers.zh-CN.md) require an opt-in build.
[Known gaps](../p13-outstanding.csv) include optional builds and tools.
Use an isolated library path for evaluation.
The [P13 native checks](../release.zh-CN.md)
cover both Linux targets and an opt-in `plugin-discovery` build. C clients can read HEIC
and AVIF files, memory buffers or [callback streams](../c-stream.csv). Outputs include native YUV and monochrome
planes with 8, 10 or 12 significant bits, RGB8/RGBA8, and big- or little-endian
RGB(A) words. The [357-file comparison](../c-planes.csv) uses one C binary
with both libraries and checks visible rows separately for each channel.
The same clients check [resource limits](../c-limits.csv), [warnings](../c-warnings.csv),
[Grid progress and cancellation](../c-progress.csv) and [decode options](../c-options.csv).
[C and C++ clients](../c-catalog.csv) built with the upstream headers also
check thumbnails, auxiliary and depth images, Grid tiles, ICC/NCLX, properties
and metadata. The [ISO gain map tests](../c-gain-cases.csv) follow the
`tmap` references and decode both inputs independently.
The [encoding tests](../c-encode.csv) use the same C and C++ clients to create
and fill images, select x265 or libaom, set parameters and write HEIC or AVIF
to files and callbacks. Both libraries read each other's output. An additional
[quality and size comparison](../c-encode-public.csv) uses eight public images.
[32 cross-read cases](../c-author.csv) cover thumbnails, auxiliary and depth
images, Exif, XMP, generic metadata and item properties. In two cases the Rust
writer preserves a URI type omitted by libheif 1.23.7.
[Derived image tests](../c-derived.csv) cover whole and incremental grids,
overlays with grid and identity inputs, and ISO and Apple gain maps.
[Region tests](../c-areas.csv) cover cropping and extracting areas across
14 pixel layouts. [Display and brand tests](../c-display.csv) check static HDR
properties, pixel aspect ratios and file brands on HEIC and AVIF output.
[Sequence tests](../c-sequences.csv) cover HEIC and AVIF tracks, repeats, timestamps and
metadata. All [119 public animation frames](../c-sequences-public.csv) match the reference
in duration and visible YUV bytes. The [plugin test](../c-plugins.csv) loads the original
libaom encoder and decoder. [Go](../../bindings/go/check.sh) and [Node](../../bindings/node/check.sh)
clients exercise both providers. See the [browser playback tests](../p194-web.zh-CN.md) for WebAssembly coverage.

Build the shared library with the x265 and libaom development packages alongside
dav1d and libde265. Memory budgets cover a subset of allocations. Use an application-local
installation while testing a replacement. The [compatibility inventory](../compatibility.zh-CN.md) tracks
implementation and verification separately for each upstream declaration, behavior,
option, codec combination and test case. [Generate a searchable offline view](../../CONTRIBUTING.md#compatibility-inventory).

[功能兼容性矩阵](../compatibility.zh-CN.md) · [中文开发计划](../roadmap.zh-CN.md) · [性能验收方法](../benchmarks.zh-CN.md) · [本地素材与自托管 runner](../corpus.zh-CN.md)

## Verification reports

[P23 comparison](../p23.zh-CN.md) · [Player entry points](../p23/p232-entry.csv) · [CMYK and YCCK](../p23/p233-ink.csv) · [Decoder retries](../p23/p234-retries.csv) · [Historical C and C++ clients](../p23/p235-history.csv) · [P22 baseline](../p22.zh-CN.md)

[P19 acceptance](../p19.zh-CN.md) · [Color precision](../p191-color.zh-CN.md) · [Grid and overlay](../p192-grid.zh-CN.md) · [Plugins and SDKs](../p193-distribution.zh-CN.md) · [Browser playback](../p194-web.zh-CN.md) · [Decoding and seeking](../p195-perf.zh-CN.md) · [Remaining coverage](../p19/gaps.csv)

[P18 acceptance](../p18.zh-CN.md) · [Color conversion](../p181-color.zh-CN.md) · [Grid writing](../p182-grid.zh-CN.md) · [Offline SDK builds](../p183-distribution.zh-CN.md) · [Browser playback](../p184-web.zh-CN.md) · [Remaining coverage](../p18/gaps.csv)

[P17 acceptance](../p17.zh-CN.md) · [SDK and external plugins](../p171-distribution.zh-CN.md) · [Tiled alpha and pyramid groups](../p172-images.zh-CN.md) · [Upstream branches](../p173-ports.zh-CN.md) · [Browser playback and ICC](../p174-web.zh-CN.md)

[P16 acceptance](../p16.zh-CN.md) · [ImageMagick and libvips](../p161.zh-CN.md) · [Layers and pyramids](../p162-layers.zh-CN.md) · [Tiled HDR](../p162-gain.zh-CN.md) · [Browser HEIC stills and animation](../p163-web.zh-CN.md)
