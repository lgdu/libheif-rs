# HDR and gain maps

[Guide](README.md) · [Project home](../../README.md)

To keep the stored primary image, [decode the base](images.md#decode-a-heic-or-avif-image).
For a file that declares a preferred ISO rendition, use the selection API below.
The primary image may itself use PQ or HLG.

[Apple HEIC](#apple-heic-gain-maps-and-hdr) · [ISO HEIC](#iso-21496-1-gain-maps-in-heic) · [ISO AVIF](#iso-21496-1-gain-maps-in-avif) · [Encoding](#encode-an-iso-gain-map) · [PQ and HLG](#export-pq-and-hlg)

## Follow the preferred ISO rendition

`decode_preferred_iso_rgba` is available in both `heif_heic` and `heif_avif`.
The decoder parses the index once. A visible `tmap` with the appropriate
file brand and an alternate-first `altr` group selects gain processing.
Absent a usable preference the reader decodes just the primary. An
invalid group or a failure in the selected alternate returns an error.

```rust
use heif_avif::{IsoRgbaRendition, decode_preferred_iso_rgba};

fn inspect(file: &[u8]) -> Result<(), heif_avif::DecodeError> {
    match decode_preferred_iso_rgba(file)? {
        IsoRgbaRendition::Base { image, premultiplied } => {
            println!("{} bits per channel, premultiplied={premultiplied}", image.bit_depth);
        }
        IsoRgbaRendition::Alternate(image) => {
            println!("Linear RGBA16, headroom {:.2}×", image.headroom);
        }
    }
    Ok(())
}
```

The base keeps its transfer function and alpha association in little-endian
RGBA words. The alternate has straight alpha and linear RGB. Reverse maps
can produce SDR. Use `decode_preferred_iso_rgba_with_options` to set the
worker budget for either choice. Headroom and output primaries apply only
when rendering the alternate. To inspect the file's preference without
decoding pixels, use `ImageIndex::preferred_iso_rendition`.

## Apple HEIC gain maps and HDR

For an 8-bit HEVC image with sRGB transfer (including Apple Display P3), a half-size monochrome gain map and explicit Apple XMP headroom, use the [HDR decoder](../heic-hdr.zh-CN.md). The result preserves the original primaries. Each channel is a little-endian 16-bit unsigned sample. Multiply its value by `headroom / 65535` to recover the linear intensity relative to SDR white.

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::read("photo.heic")?;
    let hdr = heif_heic::decode_hdr_with_threads(&file, 4)?;
    assert_eq!(hdr.rgb16_le.len(), 6 * hdr.width as usize * hdr.height as usize);
    Ok(())
}
```

Use `heif_heic::decode_gain_map(&file)` to read the oriented Y8 map alone, or `heif_core::ImageIndex::parse(&file)?.apple_gain_map()?` to inspect it without decoding pixels. The map can be a grid or an independent HEVC image with its own rotation and mirroring. Apple XMP version 0.2.0.0 is supported for this path. ISO-only gain maps, general ICC conversion and display tone mapping are outside this subset.

For a nested Grid or identity map, inspect `index.derived_apple_gain_map()?`.
`heif_core::mux_derived_with_apple_gain_map` packages three independent
graphs of coded images, grids and identities. Supply one-based references
local to each graph, a linear headroom in `1..=128`, and optional full-size
8/10/12-bit monochrome coverage. The gain map must be half the width and
height of the base **after** each graph's transforms. Set the premultiplied
flag only if the colour samples already include coverage.

```rust
use heif_core::{DerivedItem::Coded, mux_derived_with_apple_gain_map};

fn pack(base: &[u8], alpha: &[u8], gain: &[u8]) -> Result<Vec<u8>, heif_core::ItemError> {
    mux_derived_with_apple_gain_map(
        &[Coded(base)], Some((&[Coded(alpha)], false)), &[Coded(gain)], 4.5,
    )
}
```

Inputs are complete single-image HEIC files in the supported writer
profiles. The [round-trip tests](../p20/apple.csv) cover the auxiliary
link, the XMP packet and HDR pixels. Automatic HDR playback on a phone
depends on its gallery and display.

## ISO 21496-1 gain maps in HEIC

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
[8/10-bit PQ or 10-bit BT.2020 HLG bases for reverse mapping](../heic-iso10.zh-CN.md). It reads one or three gain parameter sets.
With three sets, use
`decode_iso_gain_map_rgb` for the oriented RGB8 map or
`decode_iso_gain_map_rgb10_with_threads` for packed little-endian RGB10. Composition uses
separate R, G and B curves, including when the input is monochrome. The gain
map may be full, half or quarter size along each axis. Three sets also
support proportional scales between 1× and 4× after orientation. A labelled Samsung
4:2:0 gain grid with one parameter set contributes its Y plane. Supported
HDR Vivid layouts check the original chroma samples that contribute to the
visible region, including samples shared across an odd crop boundary. The result
has the same linear RGB16 layout as the Apple decoder. See the
[scalar camera tests](../heic-iso.zh-CN.md),
[RGB support and limits](../heic-iso-rgb.zh-CN.md),
[RGB gain-map performance](../heic-rgb-fast.zh-CN.md) and the
[local benchmark](../../benchmarks/heic-iso/README.md).

For a base with alpha, call `heif_heic::decode_iso_hdr_rgba_with_options(&file, options)`
or, for Apple gain maps on HEVC grids, `heif_heic::decode_hdr_rgba(&file)`.
Both return straight linear RGBA16 with the same alpha semantics as AVIF below.
See [transparent HEIC and AVIF validation](../gain-alpha.zh-CN.md).

## ISO 21496-1 gain maps in AVIF

Use `heif_avif::decode_iso_hdr(&file)` to render an opaque AV1 base
(single image or grid) to linear RGB16. Use `decode_iso_hdr_with_options` to select
display headroom, output primaries and a thread budget. The decoder accepts
8- and 10-bit sRGB bases and supports reverse mapping from PQ and HLG.

Read the gain samples separately with `decode_iso_gain_map` for Y8,
`decode_iso_gain_map_rgb` for RGB8 or `decode_iso_gain_map_rgb10_with_threads`
for RGB10. Three-channel maps can scale independently on each axis
from one eighth to twice the base dimensions. The decoder handles coded,
Grid and identity roots. It interpolates gain values at pixel centres
before applying the per-channel gamma. The ten-bit path preserves the
two low bits all the way through interpolation.

For straight or premultiplied input, use `heif_avif::decode_iso_hdr_rgba_with_options(&file, options)`.
The returned `HdrRgbaImage::rgba16_le` contains four little-endian words per pixel.
RGB uses the same linear headroom as the opaque API. Alpha spans 0 to 65535
independently of headroom. Opaque inputs get full coverage. Premultiplied
bases are unassociated at the original alpha depth before linearisation and
gain. The default path returns straight samples and clears RGB at zero coverage
for associated inputs. Call `image.into_premultiplied_rgba16_le()` to consume
the result and obtain associated linear RGBA16. See the [official sample regression](../avif-alpha.zh-CN.md)
for the four PQ fixtures, reference comparisons and limitations.

For the libavif integer linear output convention, use
`heif_avif::decode_iso_hdr_rgba_libavif(&file, threads, display_headroom_stops)`.
This opt-in profile scales an 8-bit 4:2:0 gain texture in YUV before applying
it to a full-range 10-bit 4:4:4 PQ base. Output uses BT.2020 primaries and
clips at SDR white (`headroom == 1.0`). The default renderer preserves the
extended display range. See [results on both platforms](../avif-hdr.zh-CN.md).

For transformed grid tiles, this renderer assembles the base, coverage
and gain planes in display coordinates. To reproduce the coded tiles used
by libavif 5fe987bb, call `decode_iso_hdr_rgba_libavif_with_tiles` with
`AvifTileTransforms::Stored` as the fourth argument. This can reveal margins
normally hidden by the crop. [Comparison fixtures](../p20/pq.csv) include
straight and associated alpha at three display headrooms. This PQ path
requires a 4:2:0 gain texture after the transforms. It rejects crops that
would require 4:4:4 resampling.

See the [public AVIF samples and interoperability results](../avif-gain.zh-CN.md)
and [reproduction instructions](../../benchmarks/avif-gain/README.md).

## Encode an ISO gain map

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
does not copy EXIF, XMP, ICC profiles
or thumbnails from another file.

To store an existing RGB10 map, set `metadata.channels` to 3 and pass
six bytes per pixel to `IsoRgb10Input`. Each little-endian word must
be in `0..=1023`. The writer uses lossless identity 4:4:4 for the gain
texture. Base compression remains independent. For incremental input,
use `GridEncoder::new_rgb10` with `GridEncodeOptions::color` set to
`EncodeMode::Lossless`. In AVIF files for strict libavif, apply the same
rotation to both inputs and match the alpha depth to the base.

```rust
use heif_avif::{EncodeError, IsoBase, IsoRgb10Input, encode_iso_gain_map_rgb10};

fn store_gain(base: IsoBase<'_>, gain: IsoRgb10Input<'_>) -> Result<Vec<u8>, EncodeError> {
    encode_iso_gain_map_rgb10(base, gain, None, Default::default(),
                              None, 1, Default::default())
}
```

For HEIC, use the same call from `heif_heic`. Three-channel HEIC gain
dimensions must scale proportionally from one quarter to the full base.
See [the RGB10 interop results](../p20/rgb10.csv).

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
the supplied flag. See the [example and reference comparisons](../gain-alpha.zh-CN.md).

For compressed HEVC or AV1 inputs, `heif_core::mux_iso_gain_map` and
`mux_iso_gain_map_grid` reuse the coded samples without decoding them.
For tiled SDR bases, the default writer visits tiles in raster order.
To run up to four tiles at once, set `IsoEncodeOptions::tile_size` and call
`encode_iso_gain_map_with_tile_workers(base, gain, options, workers)`.
The total thread budget is shared across tiles. The gain is encoded
afterwards. Different worker counts can change the compressed bytes.
See [HEIC interoperability](../heic-gain-encode.zh-CN.md) and the
[decoder linkage and tile tests](../heic-gain-fast.zh-CN.md).

## Read or supply one layer at a time

Use `DerivedDecoder::components` for independently coded, Grid or identity
base images, alpha masks and ISO or Apple gain textures. The index resolves
the graphs together and checks their combined work budget. Pixels are
decoded on demand. Each layer has its own tile coordinates. With transforms
enabled, check `visible_rect` because a crop may hide an entire tile.

```rust
use heif_avif::{DecodeError, DerivedDecoder, PlanarImage};

fn gain_tile(file: &[u8], x: u32, y: u32) -> Result<Option<PlanarImage>, DecodeError> {
    let layers = DerivedDecoder::components(file, true)?;
    let Some(gain) = layers.gain else { return Ok(None) };
    if gain.tiling().visible_rect(x, y).is_none() {
        return Ok(None);
    }
    gain.decode_visible_tile_planar(x, y).map(Some)
}
```

For HEIC, use the same calls from `heif_heic`. Pass `false` to inspect
stored coordinates before orientation and aperture changes. Use
`tile_id` and `decode_item_planar` on the same component to inspect
an input without its parent transforms. A coded root has no child ID.
Gain samples have their original scale. Use the HDR renderer to apply
them. The independent reader requires disjoint graphs and a single
coverage root. For masks attached directly to individual colour tiles
use `GridDecoder::decode_tile_planar_with_alpha`.

With `encode` enabled, create one `GridEncoder` per canvas. Feed visible
rectangles in any order. `new_alpha` accepts packed 8-bit bytes or
little-endian 10/12-bit words through `add_tile`. Set its `color` option
to match the base and `alpha` to the mask compression mode. Use
`new_planar` with `Format::I400` for a scalar gain or `new` for RGB8.
Different layers may use different tile sizes. Reuse the compressed
tiles for additional output files or different display transforms.

```rust
use heif_avif::{EncodeError, GridEncoder, IsoEncodeOptions};
use heif_core::{IsoGainMapMetadata, IsoPresentation};

fn assemble(base: &GridEncoder, alpha: &GridEncoder, gain: &GridEncoder,
            metadata: &IsoGainMapMetadata) -> Result<Vec<u8>, EncodeError> {
    base.layer(&[]).finish_iso(
        gain.layer(&[]), Some((alpha.layer(&[]), false)), metadata,
        IsoEncodeOptions::default().alternate, IsoPresentation::default(),
    )
}
```

The flag describes the stored colour. Set it to `true` only for already
premultiplied samples. A base created with `new_rgba` or
`new_planar_with_alpha` already has coverage, so pass `None` for the
separate mask. `finish_with_alpha` writes an SDR pair without a gain
texture. `finish_apple` is available for HEIC with a half-size Y8 map.

## ISO display targets and static HDR metadata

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

## Export PQ and HLG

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
See [validation and benchmarks](../heic-icc.zh-CN.md).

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
See the [fractional and reverse tests](../heic-iso-advanced.zh-CN.md).
See the [native measurements and sample coverage](../heic-neon.zh-CN.md). Short HDR grids may use fewer
concurrent decoders than the requested thread limit to reduce peak memory.
See the [display tests and limitations](../heic-display.zh-CN.md) and
[BT.2020 performance results](../heic-bt2020.zh-CN.md).

## OPPO local HDR and HEIF metadata diagnostics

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

## Huawei HEIC gain maps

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
See the [camera tests and calibration limits](../heic-huawei.zh-CN.md).
