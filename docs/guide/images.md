# HEIC and AVIF still images

[Guide](README.md) · [Project home](../../README.md)

[Decoding](#decode-a-heic-or-avif-image) · [Grids](#grids-and-overlays) · [Alpha and depth](#collections-thumbnails-alpha-and-depth) · [HEIC encoding](#encode-a-heic-image) · [AVIF encoding](#encode-an-avif-image) · [HDR](hdr.md)

## Decode a HEIC or AVIF image

Use `heif_heic::decode` for HEIC or `heif_avif::decode` for AVIF. Both return the primary image as packed RGB8. For transparent images, [decode to RGBA](#choosing-rgba-precision).

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.heic")?;
    let image = heif_heic::decode(&file)?;
    assert_eq!(image.rgb.len(), image.width as usize * image.height as usize * 3);
    Ok(())
}
```

The Linux decoders link directly to their respective native libraries. The Rust decoders run without the original libheif shared library. Use Rust 1.85 or later and libde265 1.x from 1.0.7 onwards for HEIC.

```sh
sudo apt-get install -y build-essential pkg-config libde265-dev libdav1d-dev libjpeg-dev libopenjp2-7-dev libopenh264-dev libx265-dev libaom-dev
cargo test --workspace --locked
cargo run --release --locked -p heif-heic --example decode-heic -- /path/to/photo.heic > heic.ppm
cargo run --release --locked -p heif-avif --example decode -- /path/to/photo.avif > avif.ppm
```

### Reuse an AVIF RGB8 buffer

For batches of opaque AVIF pictures, keep a `Vec<u8>` across requests. The
writer replaces its contents and grows the allocation only when needed.
Use the bytes after the outer decode and the inner conversion both succeed.

```rust
fn read_into(data: &[u8], rgb: &mut Vec<u8>) -> Result<(u32, u32), Box<dyn std::error::Error>> {
    let (width, height, converted) = heif_avif::with_decoded_planes(data, |view| {
        (view.width(), view.height(), view.write_avif_rgb8(rgb))
    })?;
    converted?;
    Ok((width, height))
}
```

For a single coded image the callback borrows the decoded planes. Grids
require a planar canvas for this API. Prefer `decode_with_threads` for a
one-off RGB8 grid so the decoder can stage tiles directly in the output.

### Decoder backends

The default decoders are libde265 for HEIC and dav1d for AVIF. Enable `libaom-decoder` for AVIF or `ffmpeg` for either format to [select another decoder](../decoder-backends.zh-CN.md). Install `libaom-dev` or `libavcodec-dev libavutil-dev` for the corresponding feature. `available_decoders()` reports the registered implementations. Explicit selections never fall back. The FFmpeg AV1 decoder in our Linux build uses libdav1d.

```rust
use heif_avif::{DecoderBackend, decode_planar_with_backend};

fn load(data: &[u8]) -> Result<heif_avif::PlanarImage, heif_avif::DecodeError> {
    decode_planar_with_backend(data, 4, DecoderBackend::Libaom)
}
```

The optional backends support opaque stills and animation tracks including Alpha and depth. For standalone transparent images, HDR composition or AV1 spatial layer selection, use the existing specialized APIs. [Plugin comparisons](../decoder-interop.csv) cover 114 cases including delayed output, looping and sample description changes. [Public track tests](../decoder-tracks.csv) compare 46 playback runs to the defaults.

### Grids and overlays

For a single tile with the same bilinear chroma as the full canvas, use
`GridDecoder::decode_visible_tile_interpolated(x, y)` or
`decode_visible_tile_interpolated_with_alpha(x, y)`. Both return the original
bit depth in 4:4:4 or monochrome. A 4:2:0 tile can need up to eight neighbours
and 4:2:2 up to two. An independently tiled alpha mask uses a single whole
image request. For native, unfiltered planes, use `decode_visible_tile_planar`.

Both decoders support single-level grids in [HEIC](../heic-grid.zh-CN.md) and [AVIF](../avif-gain.zh-CN.md). For RGB8, call `decode`, `decode_with_threads` or `decode_item` with the primary ID. Inspect the layout with `heif_core::Grid::parse(&file)`. Use `heif_heic::decode_with_threads(&file, 4)` to request up to four independent tiles at a time. The decoder clips partial edge tiles and applies primary grid rotation and mirroring in association order. Use `decode_wide_with_threads` for packed RGB or RGBA words and `grid_format` to check the sample format across tiles. For HEIC and AVIF, `decode_rgba` and `decode_wide_rgba` also support an independently tiled alpha plane or one alpha item per colour tile. Grid and child apertures, rotations and mirrors are applied in property order.

For [nested grids and identity images](../grid-derived.zh-CN.md), both codecs
support opaque graphs through the regular `decode`, `decode_planar` and
`decode_wide` functions. Use `DerivedDecoder::new(&file, true)` to follow a
grid's direct child ID and read a tile of that child without decoding other
branches. `heif_core::mux_derived` writes a graph from compressed single-image
inputs, preserving shared references and each item's ordered transforms.
Use [`mux_derived_with_auxiliaries`](../direction-derived.zh-CN.md) for an
independent alpha image or ISO gain map attached to the root. Read these with
the full-image alpha or ISO HDR functions. For separate nested grids or
identity chains in the base, alpha and gain map, use
[`mux_derived_with_graphs`](../auxiliary-graphs.zh-CN.md).
Intermediate nodes must be opaque.
To write an Exif orientation on a single HEIC or AVIF image, enable `encode`
and use `encode_with_orientation`. Use `heif_core::mux_image_with_transforms`
to preserve compressed samples while adding ordered transforms.

For [HEIC and AVIF overlays](../overlay.zh-CN.md), use `heif_core::mux_overlay`
to place compressed images with signed offsets. Ordinary decoding returns
opaque RGB as in libheif. Use `OverlayDecoder::compose` to keep transparency
and respect premultiplied inputs. Use `mux_overlay_graph` for up to three
overlay levels. Pass opaque grids or identity chains as
[`OverlayItem::Derived`](../auxiliary-graphs.zh-CN.md) to reuse their
compressed tiles. To mix sRGB, Display P3 and BT.2020 layers in linear
light, call `OverlayDecoder::compose_linear` with the target primaries,
headroom and thread count. It returns straight RGBA16.
See the [144 single-level comparisons](../overlay.csv) and
[120 nested comparisons](../overlay-nested.csv). The latter include 48
libheif outputs rejected by both readers until the test removes an
incompatible `miaf` brand from a copy.

For [random access and Grid encoding](../grid.zh-CN.md), create
`GridDecoder::new(&file, true)` once and use `tile_id`, `decode_tile` or
`decode_visible_tile_rgba` with zero-based display indices. Pass `false`
for stored coordinates. Use `tiling().visible_rect(x, y)` to position the
visible pixels. When an alpha mask uses a different layout, the independent
unit can be the whole canvas. Use `tiling().visible_size()` for the final canvas.
The optional `decode_rgb_like_libheif()` and `decode_wide_like_libheif()`
match whole-image chroma resampling on opaque 8/10/12-bit grids.

For [native Grid planes](../grid-native.zh-CN.md), call `decode_planar`,
`decode_planar_with_alpha`, or the corresponding borrowed and buffer APIs.
`GridDecoder::decode_tile_planar` reads one tile, and
`decode_visible_tile_planar` applies the visible crop. Both also have
`_with_alpha` variants. A change in chroma phase can require 4:4:4 output.
With `encode`, use `encode_grid_planar` or `encode_grid_planar_with_alpha`
for a complete image. `GridEncoder::new_planar` and `add_planar_tile`
accept individual opaque tiles in any order. For independently encoded 8/10/12-bit
alpha, use `new_planar_with_alpha` and `add_planar_tile_with_alpha`.

[Ordered Grid transforms](../grid-custom.zh-CN.md) can be written with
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

For [background compositing](../background.zh-CN.md), call
`image.composite(Background::CHECKERBOARD)` on an RGBA8 result or
`image.composite_at(bg, (left, top))` on a displayed tile. This honours
the premultiplication flag. `AlphaImage::composite_libheif` separately
reproduces libheif 1.23.7's full-range 1/13/6 same-depth decode behaviour,
including its 8-bit 4:2:2 and 4:4:4 paths that ignore the background.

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
`heif_avif::decode_item`. See [the four official cases](../avif-alpha.zh-CN.md#原先双方拒读的四份主图).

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

See [12-bit HEIC and AVIF across all four layouts](../p6-12bit.zh-CN.md), [monochrome, 4:2:2 and native plane access](../p6-planes.zh-CN.md), [HEIC decoding](../heic-decode.zh-CN.md), [AVIF 8-bit 4:2:0](../avif-decode.zh-CN.md), [AVIF 10-bit 4:2:0 and 8-bit 4:4:4](../p6.zh-CN.md) and [10-bit HEIC 4:2:0 and AVIF 4:4:4](../p6-depth.zh-CN.md).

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

Use `heif_core::mux_images` to combine 1–1000 canonical independent images from these encoders without recompression. IDs start at 1 in input order. Choose a primary image by ID. The codec must be the same throughout the collection. You can mix RGB8 and 8/10/12-bit native images with different sampling and color layouts. The resulting collection is limited to 100 distinct properties and 256 MiB. See [supported layouts and reference checks](../p7-collections.zh-CN.md).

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

A top-level picture can have multiple thumbnails, one matching alpha plane and a monochrome depth image of a different size or depth. `decode_depth(&file, master_id)` reads the associated depth image in its native format. Use `ImageIndex::depth_representation(master_id)` to read depth SEI and `ImageIndex::camera_intrinsics(depth_id)` for that item's own `cmin`. On a full-range depth plane, `depth_distance_at(x, y, &representation, stereo)` returns axial Z in the calibration's units. Uniform disparity requires rectified stereo parameters. Nonlinear curves are preserved without inferring a distance. See the [editing example, limits and reference checks](../p7-relationships.zh-CN.md).

With `encode` enabled, `encode_with_thumbnail(&image, mode, max_edge)` includes a smaller RGB8 image when needed. `heif_core::mux_collection(&first, &second, 2)` joins two canonical, same-codec RGB8 files from these encoders with matching layouts, selecting the second as primary. `mux_thumbnail` accepts a smaller second image.

Use `encode_rgba(&rgba, width, height, mode, premultiplied)` to write RGBA8 and `decode_rgba(&file)` to recover samples and the premultiplication flag. Set the flag only for samples already premultiplied by the caller. The short form applies one quality setting to both color and alpha. Lossy encoding can change alpha. As in libheif, HEIC alpha uses x265’s automatic thread settings by default. Use `encode_rgba_with_threads(&rgba, width, height, mode, premultiplied, threads)` to bound both sequential passes. An explicit thread budget can change the encoded bytes. See [scope, reference checks and known differences](../p6-pixels-p7.zh-CN.md).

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
This returns a new file and preserves the encoded samples. See the [metadata examples](../annotations.zh-CN.md)
and [compressed captions and movie edits](../annotation-updates.zh-CN.md).

### Regions and masks

Use `ImageIndex::region_item_ids(image_id)` and `region_item(id)` to read
points, rectangles, ellipses, polygons, polylines and masks. Map reference
coordinates with `region_transform`. Use `libheif_region_transform` to
reproduce libheif 1.23.7's quarter-turn X coordinate behavior. Both return
signed extents. `decode_region_mask` in either codec crate extracts the
native plane without resizing it to the region.

`RegionWriter::add_encoded_mask` imports an AV1 or HEVC image and its derived
inputs without transcoding. `heif_sequence::decode_region_mask` selects the
codec from the mask, so the image and mask can use different codecs. See the [228 comparisons and examples](../regions.zh-CN.md).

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

See the [mixed-depth and HDR results](../alpha-depth.zh-CN.md)
and the [same-depth performance report](../p7-alpha.zh-CN.md).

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

Use `encode_with_threads(rgb, width, height, quality, threads)` for 1–64 threads. Quality 0–100 is lossy. The benchmark explicitly selects `medium` in upstream libheif to match the fixed Rust preset. Upstream defaults to `slow`. Odd dimensions and small images use edge replication and a clean aperture. With x265 build 199 (3.5) or newer, the encoder matches libheif's 16, 32 or 64 pixel coding tree unit (CTU) based on the shorter visible edge. Older builds keep CTU 64 and can produce different files for small images. See [HEIC encoding](../heic-encode.zh-CN.md) and [small-image results](../p6.zh-CN.md).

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

### Select SharpYUV

The current branch includes [sharpyuv-rs](https://github.com/lgdu/sharpyuv-rs)
by default. Choose it for RGB8 to 4:2:0 encoding with either codec's
`encode` feature enabled. The existing `encode` function keeps averaging.

```rust
let avif = heif_avif::encode_with_downsampling(
    &rgb, width, height, 80, heif_avif::ChromaDownsampling::SharpYuv,
)?;
```

For HEIC, replace `heif_avif` with `heif_heic`. This explicit request returns an
error if SharpYUV is disabled. The Rust implementation selects AVX2 or NEON
when available. It requires no system libsharpyuv. To match a reference build
without the filter, set `HEIF_RS_DISABLED=sharpyuv` at build time or configure
CMake with `-DWITH_LIBSHARPYUV=OFF`.

## Choose a planar encoder

The default encoders remain libaom for AVIF and x265 for HEIC. Enable
`heif-avif/rav1e`, `heif-avif/svt` or `heif-heic/kvazaar` to [select a different encoder](../alt-encoders.zh-CN.md).
Each feature includes `encode` and requires the corresponding native library.
Use `encode_planar_with_backend` for stills, `encode_planar_with_alpha_backends`
for separate color and Alpha choices, or call `SequenceEncoder::set_backends`
before the first frame. A disabled or incompatible encoder returns an error.
SVT requires 8/10-bit 4:2:0 input. Select libaom for its monochrome Alpha.
Kvazaar supports one active encoder per process. Pair it with x265 for animation Alpha.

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
