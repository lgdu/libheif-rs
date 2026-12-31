// SPDX-License-Identifier: LGPL-3.0-or-later
//! Use [`SequenceDecoder`] for native-depth HEIC animation frames.
//! Decode a static 8-, 10- or 12-bit HEIC picture from an in-memory file.
//! Supported source layouts are monochrome, 4:2:0, 4:2:2 and 4:4:4.
//! Rust reads the container, validates HEVC framing and returns RGB8, wide RGB(A) or
//! native-depth YUV from borrowed libde265 planes. The optional `encode`
//! feature adds lossy and lossless encoding for full-range inputs in those
//! layouts and bit depths, plus RGB8. The installed x265 must support the
//! requested bit depth. No libheif linkage is required.
//!
//! [`decode`], [`decode_planar`] and [`decode_wide`] accept opaque nested
//! grids and identity images. [`DerivedDecoder`] provides random access
//! to their inputs, including hidden sub-grids. [`heif_core::mux_derived`]
//! writes these graphs from compressed single-image files.
//!
//! Independent pictures apply their aperture, rotation and mirror in
//! property order, including planar output and an independently transformed
//! alpha mask. The `encode` feature adds `encode_with_orientation` for Exif
//! values 1–8 and `encode_with_transforms` for ordered properties.
//!
//! For overlays (`iovl`), [`decode_planar`] returns opaque planar RGB
//! (G, B, R order, matrix 0). [`OverlayDecoder::compose`] preserves canvas
//! opacity and respects premultiplied inputs. [`heif_core::mux_overlay`]
//! places existing coded pictures without re-encoding them.
//!
//! [`GridDecoder`] supports native tiles, ordered clean apertures and child
//! transforms. The `encode` feature adds `encode_grid_planar` and
//! `encode_grid_planar_with_alpha`. Planar output preserves sample depth,
//! with 4:4:4 promotion where a transform cannot preserve chroma phase.
//!
//! RGB and plain planar entry points reject stored alpha. Depth and other
//! auxiliary images alone do not affect coverage. Use [`decode_depth`] for
//! native depth samples and [`decode_rgba`] for optional 8-bit alpha.
//! Use [`decode_planar_with_alpha`] for native alpha and [`decode_wide_rgba`]
//! for 16-bit RGBA words preserving all alpha levels. Pass [`AlphaPrecision::Libheif`]
//! to [`decode_wide_rgba_with_precision`] or [`decode_rgba_with_precision`]
//! to reproduce libheif 1.23.7 quantization.
//! The `encode` feature adds `encode_rgba`,
//! `encode_rgba_with_options`, `encode_planar_with_alpha` and
//! `encode_planar_with_alpha_depth` for independent 8/10/12-bit coverage.
//! Use [`RgbaImage::convert_alpha`] or [`WideImage::convert_alpha`] to switch
//! between straight and premultiplied codes after decoding. Native planes
//! retain the original values and each plane's own precision.
//!
//! For linear HDR with alpha, use [`decode_iso_hdr_rgba_with_options`]
//! for ISO 21496-1 or [`decode_hdr_rgba`] for an Apple gain map. Both
//! unassociate encoded RGB before applying transfer and gain.

use heif_core::{FileType, ImageIndex, ItemError, PrimaryItem};
use std::fmt;

#[path = "../../native/alpha_grid.rs"]
mod alpha_grid;
mod aperture;
#[cfg(feature = "encode")]
#[path = "../../native/encode_rgba.rs"]
mod encode_rgba;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
mod kvazaar;
#[cfg(feature = "encode")]
pub use kvazaar::KvazaarParameters;
#[cfg(feature = "encode")]
#[path = "../../native/player.rs"]
mod player;
#[cfg(feature = "encode")]
pub use player::PlayerTranscodeError;
#[cfg(feature = "encode")]
#[path = "../../native/grid_builder.rs"]
mod grid_builder;
#[cfg(feature = "encode")]
pub use encode_rgba::{
    encode_planar_with_alpha, encode_planar_with_alpha_and_transforms,
    encode_planar_with_alpha_depth, encode_planar_with_transforms, encode_rgba,
    encode_rgba_with_options, encode_rgba_with_threads, encode_rgba_with_transforms,
    encode_with_orientation, encode_with_transforms,
};
#[cfg(feature = "encode")]
pub use grid_builder::{GridEncoder, GridLayer};
#[cfg(feature = "encode")]
pub use heif_core::{CttsVersion, GridTransform};
#[cfg(feature = "encode")]
#[path = "../../native/thumbnail.rs"]
mod thumbnail;
#[cfg(feature = "encode")]
#[path = "../../native/unc_encode.rs"]
mod unc_encode;
#[cfg(feature = "encode")]
#[doc(hidden)]
pub use encoder::sequence_config as plugin_sequence_config;
#[cfg(feature = "encode")]
pub use encoder::{
    DerivedIsoGainMap, EncodeError, EncoderBackend, EncoderChoice, GridEncodeOptions,
    HevcGopOptions, IsoAlphaGrid, IsoAlphaInput, IsoBase, IsoEncodeOptions, IsoGainInput,
    IsoGridOptions, IsoRgb10Input, SequenceEncoder, SequenceEncodingOptions, StillControls,
    derive_iso_gain_map, encode, encode_controlled, encode_grid, encode_grid_planar,
    encode_grid_planar_with_alpha, encode_grid_rgba, encode_hdr_with_threads, encode_iso_gain_map,
    encode_iso_gain_map_grids, encode_iso_gain_map_rgb10, encode_iso_gain_map_tiled,
    encode_iso_gain_map_with_alpha, encode_iso_gain_map_with_alpha_and_tile_workers,
    encode_iso_gain_map_with_presentation, encode_iso_gain_map_with_tile_workers, encode_lossless,
    encode_lossless_with_threads, encode_planar, encode_planar_in_place,
    encode_planar_in_place_with_threads, encode_planar_with_alpha_backends,
    encode_planar_with_backend, encode_planar_with_chroma_location, encode_planar_with_threads,
    encode_tiled_planar, encode_tiled_planar_with_alpha, encode_with_downsampling,
    encode_with_threads, planar_input_capacity,
};
pub use heif_core::{
    AnnotationWriter, AuxiliaryOptions, AuxiliaryStream, CameraExtrinsics, CameraIntrinsics,
    CameraProjection, DepthCalibration, DepthCalibrationSample, DepthCalibrationTimeline,
    DepthRepresentation, DepthType, FragmentCheckpoint, FragmentPacket, FragmentReader,
    FragmentStatus, FragmentWindow, ItemMetadata, MetadataSample, OmafProjection, SampleMetadata,
    SequenceDecodingOptions, SequenceEdit, SequenceEditList, SequenceEntry, SequenceLimits,
    SequenceMovie, SequenceMuxer, SequencePlays, SequenceReference, SequenceTrack,
    StereoCalibration, TaiClockInfo, TaiTimestamp, TextItem, TrackMetadata, VisualHandler,
};
#[cfg(feature = "encode")]
pub use heif_pixels::{
    AlphaOptions, ChromaDownsampling, ChromaUpsampling, EncodeMode, SequenceColorOptions,
    SequenceContentKind, SequenceGop, SequenceProfile,
};
#[cfg(feature = "encode")]
pub use thumbnail::encode_with_thumbnail;
#[cfg(feature = "encode")]
pub use unc_encode::encode_uncompressed_yuv;
#[path = "../../native/grid/mod.rs"]
mod grid;
#[cfg(all(test, feature = "encode"))]
#[path = "../../native/icc_fixture.rs"]
mod icc_fixture;
#[cfg(feature = "bench")]
mod stages;

/// Apply the parent Grid orientation to one independently decoded tile.
#[doc(hidden)]
pub fn orient_tile(
    image: heif_pixels::PlanarImage,
    ops: &[heif_core::Orientation],
    profile: Option<heif_core::Nclx>,
) -> Result<heif_pixels::PlanarImage, DecodeError> {
    grid::planar::transform(image, ops, None, 0, profile)
}

/// Apply the ordered item properties to a planar frame returned by a
/// decoder plugin. Both AV1 and HEVC use the same sample geometry.
#[doc(hidden)]
pub fn transform_plugin_plane(
    image: heif_pixels::PlanarImage,
    index: &heif_core::ImageIndex<'_>,
    item: &heif_core::PrimaryItem<'_>,
) -> Result<heif_pixels::PlanarImage, DecodeError> {
    let (ops, at) = index
        .coded_transforms(item.id)
        .map_err(DecodeError::Container)?;
    grid::planar::transform(image, &ops, item.clean_aperture, at, item.color)
}

#[doc(hidden)]
pub use grid::decode_strict_grid_rgb8;
pub use grid::{DerivedDecoder, GridDecoder, GridTiling, OverlayDecoder, grid_format};
#[path = "../../native/hdr/mod.rs"]
mod hdr;
pub use hdr::huawei::{
    HuaweiGainCurve, decode_huawei_gain_map, decode_huawei_hdr, decode_huawei_hdr_with_threads,
    decode_huawei_sdr_with_threads,
};
#[cfg(feature = "oppo")]
pub use hdr::oppo::{
    decode_oppo_gain_map, decode_oppo_gain_map_with_threads, decode_oppo_hdr,
    decode_oppo_hdr_with_threads,
};
pub use hdr::{
    GainMap, HdrImage, HdrPrimaries, HdrRgbaImage, HdrTransfer, IccDeviceLink, IccGray, IccIntent,
    IccLut, IccSource, IccTarget, IsoHdrOptions, IsoRgbaRendition, Rgb10GainMap, RgbGainMap,
    RgbPrimaries, SdrToneMap, base_transfer, decode_gain_map, decode_gain_map_with_threads,
    decode_hdr, decode_hdr_rgba, decode_hdr_rgba_with_threads, decode_hdr_with_threads,
    decode_icc_bt2020_with_intent, decode_icc_bt2020_with_threads, decode_iso_gain_map,
    decode_iso_gain_map_rgb, decode_iso_gain_map_rgb_with_threads,
    decode_iso_gain_map_rgb10_with_threads, decode_iso_gain_map_with_threads, decode_iso_hdr,
    decode_iso_hdr_rgba, decode_iso_hdr_rgba_with_options, decode_iso_hdr_rgba_with_threads,
    decode_iso_hdr_with_options, decode_iso_hdr_with_threads, decode_preferred_iso_rgba,
    decode_preferred_iso_rgba_with_options,
};
#[path = "../../native/backend.rs"]
mod backend;
mod hevc;
#[doc(hidden)]
pub use hevc::{coded_pixels, sequence_coded_pixels, sequence_packet_pixels};
mod native;
pub use backend::{
    available_decoders, decode_planar_with_backend, decode_with_backend, decoder_info,
};
pub use heif_core::{
    ContentLightLevel, DecoderBackend, DecoderInfo, HdrMetadata, IsoPresentation, IsoRendition,
    IsoRenditionProperties, MasteringDisplayColourVolume,
};
mod sequence;
pub use sequence::{SequenceCursor, SequenceDecoder, SequenceFrame};
#[path = "../../native/rgba.rs"]
mod rgba;
#[path = "../../native/transform.rs"]
mod transform;
pub use heif_pixels::{
    AlphaImage, AlphaMode, AlphaPrecision, Background, CompositeImage, CompositeMode, RgbaImage,
};
pub use rgba::{
    decode_depth, decode_item_planar_with_alpha, decode_item_rgba, decode_item_rgba_with_precision,
    decode_item_wide_rgba, decode_item_wide_rgba_with_precision, decode_planar_with_alpha,
    decode_planar_with_alpha_and_threads, decode_planar_with_alpha_into,
    decode_planar_with_alpha_into_and_threads, decode_planar_with_native_alpha_into,
    decode_planar_with_native_alpha_into_and_threads, decode_region_mask, decode_rgba,
    decode_rgba_with_precision, decode_rgba_with_threads, decode_rgba_with_threads_and_precision,
    decode_tile_canvas, decode_tiled_packet, decode_transformed_rgb8_observed, decode_wide_rgba,
    decode_wide_rgba_with_precision, decode_wide_rgba_with_threads,
    decode_wide_rgba_with_threads_and_precision, with_decoded_alpha_planes,
    with_decoded_alpha_planes_with_threads, with_item_planes, with_item_planes_observed,
};

pub use heif_pixels::{
    ChromaFilter, Format, Image, MAX_PIXELS, PixelError, PlanarImage, PlanarInfo, PlaneView,
    WideFormat, WideImage,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// A compatible decoder was explicitly requested but is not available.
    BackendUnavailable(DecoderBackend),
    /// Failure in a selected alternative decoder.
    Backend(DecoderBackend),
    Container(ItemError),
    Unsupported(&'static str),
    Invalid(&'static str),
    /// The output slice cannot hold all visible planes. No bytes were written.
    OutputTooSmall {
        required: usize,
    },
    Limit,
    Codec,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BackendUnavailable(b) => write!(f, "{b:?} decoder unavailable"),
            Self::Backend(b) => write!(f, "{b:?} failed to decode an image"),
            Self::Container(e) => e.fmt(f),
            Self::Unsupported(s) => write!(f, "unsupported HEIC {s}"),
            Self::Invalid(s) => write!(f, "invalid HEIC {s}"),
            Self::OutputTooSmall { required } => {
                write!(f, "HEIC planar output requires {required} bytes")
            }
            Self::Limit => write!(f, "HEIC resource limit exceeded"),
            Self::Codec => write!(f, "libde265 failed to decode an image"),
        }
    }
}
impl std::error::Error for DecodeError {}

/// Decode on one thread with nearest-neighbour chroma upsampling.
/// RGB8 conversion does not apply HDR tone mapping.
pub fn decode(data: &[u8]) -> Result<Image, DecodeError> {
    decode_with_threads(data, 1)
}

/// Decode an opaque grid, identity image, independent image or thumbnail
/// to RGB8 on one thread. Get its ID from [`heif_core::ImageIndex`].
/// Unknown IDs never fall back to the primary image.
pub fn decode_item(data: &[u8], id: u32) -> Result<Image, DecodeError> {
    Ok(rgb(data, Some(id), 1, None)?.into_rgb())
}

/// Decode a selected image by ID, retaining native precision and sampling.
pub fn decode_item_planar(data: &[u8], id: u32) -> Result<PlanarImage, DecodeError> {
    Ok(grid::planar::owned(data, Some(id), 1, None)?.into_planar())
}

/// Decode with an explicit thread budget (1 to 64). For an opaque primary
/// grid the budget controls concurrent tiles, with one decoding thread per tile.
/// On x86-64 and ARM64 a single-threaded still or tile runs on its calling thread.
/// RGB8 supports one level of uniform HEVC tiles, edge clipping, rotation and
/// mirroring, clean apertures and individual tile transforms.
pub fn decode_with_threads(data: &[u8], threads: u32) -> Result<Image, DecodeError> {
    Ok(run(data, threads, false, None)?.into_rgb())
}

/// Decode an opaque primary picture to packed 16-bit RGB or RGBA words.
/// 10/12-bit inputs retain their precision. 8-bit samples expand to 10 bits.
/// Supports an opaque primary grid, including rotation and mirroring.
/// For coded images [`with_decoded_planes`] and [`PlaneView::write_wide_rgb`] can reuse storage.
pub fn decode_wide(data: &[u8], format: WideFormat) -> Result<WideImage, DecodeError> {
    decode_wide_with_threads(data, format, 1)
}

/// Like [`decode_wide`], with an explicit decoder thread budget (1 to 64).
pub fn decode_wide_with_threads(
    data: &[u8],
    format: WideFormat,
    threads: u32,
) -> Result<WideImage, DecodeError> {
    match rgba::opaque_image(data, None, threads)? {
        rgba::OpaqueImage::Overlay(d) => d.decode_wide_with_threads(format, threads),
        rgba::OpaqueImage::Derived(d) => d.decode_wide_with_threads(format, threads),
        rgba::OpaqueImage::Grid(g) => {
            let out = grid::render(g, threads, None, grid::Target::Wide(format))?;
            Ok(WideImage {
                width: out.width,
                height: out.height,
                bit_depth: out.format.bit_depth().max(10),
                source_color: out.color,
                format,
                bytes: out.bytes,
            })
        }
        rgba::OpaqueImage::Coded(item) => {
            if transform::required(&item) {
                let out = transform::render(data, item, threads, None, Some(format))?;
                return Ok(WideImage {
                    width: out.width,
                    height: out.height,
                    bit_depth: out.format.bit_depth().max(10),
                    source_color: out.color,
                    format,
                    bytes: out.bytes,
                });
            }
            with_coded(item, threads, None, |pic| pic.view().to_wide_rgb(format))?
                .map_err(DecodeError::from)
        }
    }
}

/// Decode the visible planes on one thread, preserving
/// the source bit depth and chroma sampling. Monochrome returns only Y.
/// Each 10- or 12-bit sample occupies the low bits of a little-endian u16.
pub fn decode_planar(data: &[u8]) -> Result<PlanarImage, DecodeError> {
    decode_planar_with_threads(data, 1)
}

/// Like [`decode_planar`], with an explicit decoder thread budget (1 to 64).
pub fn decode_planar_with_threads(data: &[u8], threads: u32) -> Result<PlanarImage, DecodeError> {
    Ok(run(data, threads, true, None)?.into_planar())
}

/// Decode into a reusable slice on one thread. The output
/// matches [`decode_planar`] byte for byte, including little-endian 10- and
/// 12-bit samples. Coded pictures copy directly from the decoder. A grid first assembles its native planes.
///
/// Only the first [`PlanarInfo::byte_len`] bytes are written. Use
/// [`PlanarInfo::required_bytes`] for known visible dimensions and format.
/// A short slice is left untouched and [`DecodeError::OutputTooSmall`]
/// reports the required size.
pub fn decode_planar_into(data: &[u8], output: &mut [u8]) -> Result<PlanarInfo, DecodeError> {
    decode_planar_into_with_threads(data, output, 1)
}

/// Like [`decode_planar_into`], with an explicit decoder thread budget (1 to 64).
pub fn decode_planar_into_with_threads(
    data: &[u8],
    output: &mut [u8],
    threads: u32,
) -> Result<PlanarInfo, DecodeError> {
    run_into(data, output, threads, None)
}

fn run_into(
    data: &[u8],
    output: &mut [u8],
    threads: u32,
    timing: Option<&mut native::Timing>,
) -> Result<PlanarInfo, DecodeError> {
    grid::planar::visit(data, threads, timing, |view| view.copy_into(output))?
        .map_err(DecodeError::from)
}

/// Borrow the visible libde265 rows during a single callback, without
/// copying the frame. Uses one decoding thread. Each 10- or 12-bit sample
/// occupies the low bits of a native-endian u16. Use [`decode_planar`] for
/// owned planes.
///
/// The decoder releases the picture when the callback returns or unwinds.
/// Row slices cannot escape the callback.
///
/// ```compile_fail
/// fn first_row(data: &[u8]) -> &[u8] {
///     heif_heic::with_decoded_planes(data, |view| view.row(0, 0).unwrap()).unwrap()
/// }
/// ```
pub fn with_decoded_planes<T>(
    data: &[u8],
    f: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T, DecodeError> {
    with_decoded_planes_with_threads(data, 1, f)
}

/// Like [`with_decoded_planes`], with a decoder thread budget (1 to 64).
/// The callback remains synchronous and runs on the calling thread.
/// For a Grid the rows borrow an assembled, transformed planar canvas.
pub fn with_decoded_planes_with_threads<T>(
    data: &[u8],
    threads: u32,
    f: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T, DecodeError> {
    grid::planar::visit(data, threads, None, f)
}

fn run(
    data: &[u8],
    threads: u32,
    planar: bool,
    timing: Option<&mut native::Timing>,
) -> Result<heif_pixels::Output, DecodeError> {
    if planar {
        grid::planar::owned(data, None, threads, timing)
    } else {
        rgb(data, None, threads, timing)
    }
}

fn rgb(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    timing: Option<&mut native::Timing>,
) -> Result<heif_pixels::Output, DecodeError> {
    let item = match rgba::opaque_image(data, id, threads)? {
        rgba::OpaqueImage::Overlay(d) => return d.rgb(threads, timing),
        rgba::OpaqueImage::Derived(d) => return d.rgb(threads, timing),
        rgba::OpaqueImage::Grid(grid) => return grid::decode(grid, threads, timing),
        rgba::OpaqueImage::Coded(item) => item,
    };
    let item = if transform::required(&item) {
        // Some writers explicitly attach a zero rotation. Validate the full
        // property list before bypassing planar copies, even on square images.
        let index = ImageIndex::parse(data).map_err(DecodeError::Container)?;
        let (ops, crop) = index
            .coded_transforms(item.id)
            .map_err(DecodeError::Container)?;
        if let Some(layout) = grid::still::quarter_turn(&item, &ops)? {
            return grid::still::decode(item.coded_view(), layout, threads, timing);
        }
        if item.clean_aperture.is_some() || !transform::identity(&ops) {
            let image = transform::decode_ordered(item, &ops, crop, threads, timing)?;
            return grid::planar::render(image, grid::Target::Rgb);
        }
        item.coded_view()
    } else {
        item
    };
    if grid::still::compact_crop(&item)? {
        return grid::still::decode(item, grid::Transform::default(), threads, timing);
    }
    #[cfg(all(target_arch = "x86_64", target_os = "linux", feature = "prefault"))]
    {
        enum Render<F> {
            Ready(heif_pixels::Output),
            Deferred(F),
        }
        let render = with_coded(item, threads, timing, |picture| -> Result<_, DecodeError> {
            Ok(match picture.view().defer_rgb8()? {
                Some(finish) => Render::Deferred(finish),
                None => Render::Ready(picture.render(false)?),
            })
        })??;
        // The native picture and decoder are gone before expansion.
        Ok(match render {
            Render::Ready(out) => out,
            Render::Deferred(finish) => finish(),
        })
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "linux", feature = "prefault")))]
    with_coded(item, threads, timing, |picture| picture.render(false))?
}

fn check_brand(data: &[u8]) -> Result<(), DecodeError> {
    use DecodeError::*;
    let file = FileType::parse(data).map_err(|_| Invalid("file type"))?;
    if !std::iter::once(file.major_brand)
        .chain(file.compatible_brands())
        .any(|b| matches!(&b, b"heic" | b"heix" | b"mif1"))
        && !file.hevc_movie(data)
    {
        return Err(Unsupported("brand"));
    }
    Ok(())
}

fn with_coded<T>(
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Borrowed<'_, '_>) -> T,
) -> Result<T, DecodeError> {
    let (decoder, display, format) = prepare_coded(&item, threads, timing)?;
    decoder.finish(&item, display, format, consume)
}

fn tile_format(item: &PrimaryItem<'_>) -> Result<Format, DecodeError> {
    if &item.kind != b"hvc1" {
        return Err(DecodeError::Unsupported("grid tile codec"));
    }
    hevc::submit(item, |_| Ok(()))
}

fn with_tile<T>(
    item: &PrimaryItem<'_>,
    threads: u32,
    timer: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Borrowed<'_, '_>) -> T,
) -> Result<T, DecodeError> {
    let (decoder, area, format) = prepare_coded(item, threads, timer)?;
    decoder.finish(item, area, format, consume)
}

fn iso_base<'a>(index: &ImageIndex<'a>) -> Result<heif_core::Grid<'a>, DecodeError> {
    let mut base = index.iso_primary_grid().map_err(DecodeError::Container)?;
    apply_coded_aperture(&mut base)?;
    Ok(base)
}

// A coded image is presented as a one-tile grid for HDR and auxiliary
// decoding. Only move an aligned, leading crop onto the decoder view.
// The planar path keeps all other crops in the canvas operation sequence.
fn apply_coded_aperture(grid: &mut heif_core::Grid<'_>) -> Result<(), DecodeError> {
    if grid.crop_index == 0
        && grid.clean_aperture.is_some()
        && grid.tiles.len() == 1
        && grid.tiles[0].id == grid.id
    {
        let tile = &mut grid.tiles[0];
        tile.clean_aperture = grid.clean_aperture.take();
        match aperture::Area::from_item(tile, tile_format(tile)?) {
            Ok(area) => (grid.width, grid.height) = (area.width, area.height),
            Err(DecodeError::Unsupported(_)) => grid.clean_aperture = tile.clean_aperture.take(),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn prepare_coded<'a>(
    item: &PrimaryItem<'_>,
    threads: u32,
    timing: Option<&'a mut native::Timing>,
) -> Result<(native::Decoder<'a>, aperture::Area, Format), DecodeError> {
    use DecodeError::*;
    if &item.kind != b"hvc1" {
        return Err(Unsupported("primary item type"));
    }
    if item.has_orientation {
        return Err(Unsupported("orientation"));
    }
    if item.width.checked_mul(item.height).ok_or(Limit)? > MAX_PIXELS {
        return Err(Limit);
    }
    // A fresh libde265 context decodes synchronously by default. A pool
    // with only one worker adds a thread creation and join to every tile.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    let threads = if threads == 1 { 0 } else { threads };
    let mut decoder = native::Decoder::new(threads, timing)?;
    // Validate every SPS, including in-band updates, before decoding can
    // allocate a picture. push_NAL only queues data in libde265.
    let format = hevc::submit(item, |nal| decoder.push(nal))?;
    let display = aperture::Area::from_item(item, format)?;
    Ok((decoder, display, format))
}

use native::owned::decode_pair as owned_frames;

/// Private interface for the isolated measurement process.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    #[cfg(feature = "encode")]
    pub use super::encode_rgba::{run as encode_rgba, run_planar as encode_planar_with_alpha};
    #[cfg(feature = "encode")]
    pub use super::encoder::{
        planar_input_capacity, run as encode, run_lossless as encode_lossless,
        run_planar as encode_planar, run_planar_in_place as encode_planar_in_place,
        version as encoder_version,
    };
    pub use super::native::{Timing, version};
    pub use super::rgba::{
        run as decode_rgba, run_borrowed as with_decoded_alpha_planes,
        run_planar as decode_planar_with_alpha, run_planar_into as decode_planar_with_alpha_into,
    };
    pub use super::stages::{Stages, profile_grid_rgb8};
    use super::{DecodeError, PlanarInfo, PlaneView};
    #[cfg(feature = "encode")]
    pub use heif_pixels::i420_kernel;
    pub use heif_pixels::{Output, color_kernel};
    pub fn decode(
        data: &[u8],
        threads: u32,
        planar: bool,
        timing: Option<&mut Timing>,
    ) -> Result<Output, DecodeError> {
        super::run(data, threads, planar, timing)
    }
    pub fn decode_planar_into(
        data: &[u8],
        output: &mut [u8],
        threads: u32,
        timing: Option<&mut Timing>,
    ) -> Result<PlanarInfo, DecodeError> {
        super::run_into(data, output, threads, timing)
    }

    pub fn with_decoded_planes<T>(
        data: &[u8],
        threads: u32,
        timer: Option<&mut Timing>,
        f: impl FnOnce(PlaneView<'_>) -> T,
    ) -> Result<T, DecodeError> {
        super::grid::planar::visit(data, threads, timer, f)
    }
}
