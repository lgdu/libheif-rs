// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode an AVIF animation track to native planes with [`SequenceDecoder`].
//! Decode a static AVIF primary picture into RGB8, wide RGB(A) or planar YUV
//! with dav1d. Supported source formats are monochrome, 4:2:0, 4:2:2 and 4:4:4,
//! each at 8, 10 or 12 bits. The optional `encode` feature adds lossy and
//! lossless encoding of these planes or RGB8 with libaom.
//! Use [`with_decoded_planes`] to borrow rows from a coded picture or
//! an assembled grid, or [`decode_planar`] to keep an owned buffer.
//!
//! For ISO 21496-1 gain maps, [`decode_iso_hdr_with_options`] renders
//! a linear RGB16 image with configurable primaries and display headroom.
//! Use [`decode_iso_hdr_rgba_with_options`] to retain straight alpha.
//! Read the gain samples separately with [`decode_iso_gain_map`],
//! [`decode_iso_gain_map_rgb`] or [`decode_iso_gain_map_rgb10_with_threads`].
//! The `encode` feature adds `encode_iso_gain_map` and `derive_iso_gain_map`.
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

use heif_core::{FileType, ImageIndex, ItemError, PrimaryItem};
use std::fmt;

#[path = "../../native/alpha_grid.rs"]
mod alpha_grid;
#[path = "alpha_grid.rs"]
mod avif_alpha;
mod gain_scale;

#[cfg(feature = "encode")]
#[path = "../../native/encode_rgba.rs"]
mod encode_rgba;
#[cfg(feature = "encode")]
mod encoder;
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
pub use heif_core::GridTransform;
#[cfg(feature = "encode")]
#[path = "../../native/thumbnail.rs"]
mod thumbnail;
#[cfg(feature = "encode")]
pub use thumbnail::encode_with_thumbnail;
#[path = "../../native/grid/mod.rs"]
mod grid;
#[cfg(all(test, feature = "encode"))]
#[path = "../../native/icc_fixture.rs"]
mod icc_fixture;
#[doc(hidden)]
pub use grid::decode_strict_grid_rgb8;
pub use grid::{DerivedDecoder, GridDecoder, GridTiling, OverlayDecoder, grid_format};
#[path = "../../native/hdr/mod.rs"]
mod hdr;
pub use hdr::{
    AvifTileTransforms, GainMap, HdrImage, HdrPrimaries, HdrRgbaImage, HdrTransfer, IccDeviceLink,
    IccGray, IccIntent, IccLut, IccSource, IccTarget, IsoHdrOptions, IsoRgbaRendition,
    Rgb10GainMap, RgbGainMap, RgbPrimaries, SdrToneMap, base_transfer,
    decode_icc_bt2020_with_intent, decode_icc_bt2020_with_threads, decode_iso_gain_map,
    decode_iso_gain_map_rgb, decode_iso_gain_map_rgb_with_threads,
    decode_iso_gain_map_rgb10_with_threads, decode_iso_gain_map_with_threads, decode_iso_hdr,
    decode_iso_hdr_rgba, decode_iso_hdr_rgba_libavif, decode_iso_hdr_rgba_libavif_with_tiles,
    decode_iso_hdr_rgba_with_options, decode_iso_hdr_rgba_with_threads,
    decode_iso_hdr_with_options, decode_iso_hdr_with_threads, decode_preferred_iso_rgba,
    decode_preferred_iso_rgba_with_options,
};

#[path = "../../native/backend.rs"]
mod backend;
mod native;
pub use backend::{
    available_decoders, decode_planar_with_backend, decode_with_backend, decoder_info,
};
pub use heif_core::{
    ContentLightLevel, DecoderBackend, DecoderInfo, HdrMetadata, IsoPresentation, IsoRendition,
    IsoRenditionProperties, MasteringDisplayColourVolume,
};
pub use native::sequence::{SequenceCursor, SequenceDecoder, SequenceFrame, SequenceOptions};
pub use native::{dav1d_api_version, sequence_signal};
#[cfg(feature = "encode")]
mod parameters;
#[path = "../../native/rgba.rs"]
mod rgba;
#[cfg(feature = "bench")]
mod stages;
#[path = "../../native/transform.rs"]
mod transform;
#[cfg(feature = "encode")]
#[path = "../../native/unc_encode.rs"]
mod unc_encode;
#[cfg(feature = "encode")]
#[doc(hidden)]
pub use encoder::sequence_config as plugin_sequence_config;
#[cfg(feature = "encode")]
pub use encoder::{
    DerivedIsoGainMap, EncodeError, EncoderBackend, EncoderChoice, GridEncodeOptions, IsoAlphaGrid,
    IsoAlphaInput, IsoBase, IsoEncodeOptions, IsoGainInput, IsoGridOptions, IsoRgb10Input,
    SequenceEncoder, SequenceEncodingOptions, StillControls, derive_iso_gain_map, encode,
    encode_controlled, encode_grid, encode_grid_planar, encode_grid_planar_with_alpha,
    encode_grid_rgba, encode_hdr_with_threads, encode_iso_gain_map, encode_iso_gain_map_grids,
    encode_iso_gain_map_rgb10, encode_iso_gain_map_tiled, encode_iso_gain_map_with_alpha,
    encode_iso_gain_map_with_alpha_and_tile_workers, encode_iso_gain_map_with_presentation,
    encode_iso_gain_map_with_tile_workers, encode_lossless, encode_lossless_with_threads,
    encode_planar, encode_planar_with_alpha_backends, encode_planar_with_backend,
    encode_planar_with_chroma_location, encode_planar_with_threads, encode_tiled_planar,
    encode_tiled_planar_with_alpha, encode_with_downsampling, encode_with_threads,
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
pub use heif_pixels::{
    AlphaImage, AlphaMode, AlphaPrecision, Background, CompositeImage, CompositeMode, RgbaImage,
};
#[cfg(feature = "encode")]
pub use heif_pixels::{
    AlphaOptions, ChromaDownsampling, ChromaUpsampling, EncodeMode, SequenceColorOptions,
    SequenceContentKind, SequenceGop, SequenceProfile,
};
#[cfg(feature = "encode")]
pub use parameters::{Av1EncoderParameters, Av1ParameterError};
pub use rgba::{
    decode_depth, decode_item_planar_with_alpha, decode_item_rgba, decode_item_rgba_with_precision,
    decode_item_wide_rgba, decode_item_wide_rgba_with_precision, decode_planar_with_alpha,
    decode_planar_with_alpha_and_threads, decode_planar_with_alpha_into,
    decode_planar_with_alpha_into_and_threads, decode_planar_with_native_alpha_into,
    decode_planar_with_native_alpha_into_and_threads, decode_region_mask, decode_rgba,
    decode_rgba_with_precision, decode_rgba_with_threads, decode_rgba_with_threads_and_precision,
    decode_tile_canvas, decode_tiled_packet, decode_wide_rgba, decode_wide_rgba_with_precision,
    decode_wide_rgba_with_threads, decode_wide_rgba_with_threads_and_precision,
    with_decoded_alpha_planes, with_decoded_alpha_planes_with_threads, with_item_planes,
    with_item_planes_observed,
};
#[cfg(feature = "encode")]
pub use unc_encode::encode_uncompressed_yuv;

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
            Self::Unsupported(s) => write!(f, "unsupported AVIF {s}"),
            Self::Invalid(s) => write!(f, "invalid AVIF {s}"),
            Self::OutputTooSmall { required } => {
                write!(f, "AVIF planar output requires {required} bytes")
            }
            Self::Limit => write!(f, "AVIF resource limit exceeded"),
            Self::Codec => write!(f, "dav1d failed to decode the image"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Decode with one dav1d thread and nearest-neighbour chroma upsampling.
/// RGB8 conversion does not apply HDR tone mapping.
pub fn decode(data: &[u8]) -> Result<Image, DecodeError> {
    decode_with_threads(data, 1)
}

/// Decode an opaque grid, identity image, independent image or thumbnail
/// to RGB8 using one worker. Get its ID from [`heif_core::ImageIndex`].
/// For a sequence with no designated primary, a single independent
/// AV1 item can be identified with [`heif_core::PrimaryItem::avis_still`].
/// Unknown IDs never fall back to the primary image.
pub fn decode_item(data: &[u8], id: u32) -> Result<Image, DecodeError> {
    Ok(rgb(data, Some(id), 1, None)?.into_rgb())
}

/// Like [`decode_item`], retaining native precision and sampling.
pub fn decode_item_planar(data: &[u8], id: u32) -> Result<PlanarImage, DecodeError> {
    Ok(grid::planar::owned(data, Some(id), 1, None)?.into_planar())
}

/// Read native planes from a specific AV1 operating point of an independent,
/// untransformed, opaque item. `point` is a zero-based index in the sequence
/// header, not a spatial layer ID. The thread budget is 1 to 64.
///
/// Use this only when the caller knows which operating point to request.
/// An explicit `a1op` in the file must agree. The selected picture must still
/// match `lsel`, the declared dimensions and the pixel format. Missing layers
/// never trigger an automatic retry at a lower operating point.
pub fn decode_item_planar_at_operating_point(
    data: &[u8],
    id: u32,
    point: u8,
    threads: u32,
) -> Result<PlanarImage, DecodeError> {
    if point > 31 {
        return Err(DecodeError::Invalid("AV1 operating point"));
    }
    let rgba::OpaqueImage::Coded(mut item) = rgba::opaque_image(data, Some(id), threads)? else {
        return Err(DecodeError::Unsupported("derived AV1 operating point"));
    };
    if item.av1_operating_point.is_some_and(|op| op != point) {
        return Err(DecodeError::Invalid("conflicting AV1 operating point"));
    }
    item.av1_operating_point = Some(point);
    Ok(with_coded(item, threads, None, |picture| picture.render(true))??.into_planar())
}

/// One presentation selected from an explicitly temporal AV1 item.
pub struct TemporalFrame {
    /// Decoded native planes for the requested frame.
    pub image: PlanarImage,
    /// Temporal layer in the unfiltered sequence.
    pub temporal_id: u8,
    /// Spatial layer of the returned picture at this operating point.
    pub spatial_id: u8,
    /// Total visible pictures at this operating point.
    pub frame_count: usize,
}

/// Read a zero-based displayed frame within an operating point. This explicit
/// entry point handles one opaque, untransformed AV1 item. It returns the
/// highest admitted spatial layer of each unit. A movie track should use
/// the sequence decoder instead. Ordinary still decoders remain strict.
///
/// The operating point must agree with any a1op property. 'max_frames'
/// bounds all coded frames across both axes, including skipped layers.
/// The decoder checks the entire packet before returning the chosen frame.
pub fn decode_item_temporal_frame(
    data: &[u8],
    id: u32,
    point: u8,
    frame: usize,
    threads: u32,
    max_frames: usize,
) -> Result<TemporalFrame, DecodeError> {
    with_temporal(
        data,
        id,
        Some(point),
        frame,
        threads,
        max_frames,
        |p, temporal_id, spatial_id, frame_count| {
            Ok(TemporalFrame {
                image: p.render(true)?.into_planar(),
                temporal_id,
                spatial_id,
                frame_count,
            })
        },
    )?
}

/// Synchronous C-compatibility preview. Only accept explicitly signalled
/// operating points, and validate all later temporal units before success.
#[doc(hidden)]
pub fn with_item_temporal_preview<T>(
    data: &[u8],
    id: u32,
    threads: u32,
    max_frames: usize,
    consume: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T, DecodeError> {
    with_temporal(data, id, None, 0, threads, max_frames, |p, _, _, _| {
        consume(p.view())
    })
}

fn with_temporal<T>(
    data: &[u8],
    id: u32,
    point: Option<u8>,
    frame: usize,
    threads: u32,
    max_frames: usize,
    consume: impl FnOnce(native::Planes<'_>, u8, u8, usize) -> T,
) -> Result<T, DecodeError> {
    if point.is_some_and(|p| p > 31) || frame >= max_frames {
        return Err(DecodeError::Invalid("AV1 temporal selection"));
    }
    let rgba::OpaqueImage::Coded(mut item) = rgba::opaque_image(data, Some(id), threads)? else {
        return Err(DecodeError::Unsupported("derived AV1 temporal item"));
    };
    let point = point
        .or(item.av1_operating_point)
        .ok_or(DecodeError::Unsupported("AV1 picture layout"))?;
    if item.av1_operating_point.is_some_and(|op| op != point) {
        return Err(DecodeError::Invalid("conflicting AV1 layer"));
    }
    item.av1_operating_point = Some(point);
    with_packet(&item, DecoderBackend::Dav1d, |packet, item, expected| {
        let units =
            heif_core::av1::temporal_units(packet, point, max_frames).map_err(|e| match e {
                ItemError::Limit => DecodeError::Limit,
                ItemError::Unsupported(reason) => DecodeError::Unsupported(reason),
                other => DecodeError::Container(other),
            })?;
        let requested = units
            .get(frame)
            .ok_or(DecodeError::Invalid("AV1 temporal frame"))?;
        let spatial_id = requested.spatial_mask.ilog2() as u8;
        if item.av1_spatial_layer.is_some_and(|id| id != spatial_id) {
            return Err(DecodeError::Invalid("conflicting AV1 spatial layer"));
        }
        // Drain every admitted picture. The last picture in each unit is
        // the output, earlier ones may be inter-layer prediction inputs.
        let mut layers = Vec::new();
        let mut target = 0;
        for (idx, unit) in units.iter().enumerate() {
            layers
                .try_reserve(unit.spatial_mask.count_ones() as usize)
                .map_err(|_| DecodeError::Limit)?;
            for sid in 0..4 {
                if unit.spatial_mask & (1 << sid) != 0 {
                    layers.push((unit.temporal_id << 5) | (sid << 3));
                }
            }
            if idx == frame {
                target = layers.len() - 1;
            }
        }
        native::decode_temporal(packet, item, expected, threads, &layers, target, |p| {
            consume(p, requested.temporal_id, spatial_id, units.len())
        })
    })
}

/// Decode an individual coded item's indexed AV1 prefix through one spatial
/// layer. For a grid or transparent image, address each coded tile or alpha
/// item separately. No alpha composition or canvas transform is applied.
/// The caller
/// supplies its operating point and expected dimensions, which the decoded
/// picture must match. Explicit file selectors are respected. No automatic
/// retry with a different layer or point is performed.
pub fn decode_indexed_layer(
    data: &[u8],
    id: u32,
    layer: u8,
    point: u8,
    size: (u32, u32),
    threads: u32,
) -> Result<PlanarImage, DecodeError> {
    use DecodeError::{Container, Invalid, Unsupported};
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    let index = ImageIndex::parse(data).map_err(Container)?;
    let mut item = index.resolve(id).map_err(Container)?;
    if &item.kind != b"av01"
        || point > 31
        || layer > 3
        || size.0 == 0
        || size.1 == 0
        || size.0 > item.width
        || size.1 > item.height
        || item.av1_operating_point.is_some_and(|op| op != point)
        || item.av1_spatial_layer.is_some_and(|pos| pos != layer)
    {
        return Err(Invalid("AV1 layer selection"));
    }
    let layers = index
        .av1_layers(id)
        .map_err(Container)?
        .ok_or(Unsupported("missing AV1 layer index"))?;
    let layers = layers.checked(&item.data).map_err(Container)?;
    let bytes = layers.prefix_len(layer).map_err(Container)?;
    if layer as usize + 1 == layers.lengths().len() && size != (item.width, item.height) {
        return Err(Invalid("AV1 layer dimensions"));
    }
    item.av1_spatial_layer = Some(layer);
    item.av1_operating_point = Some(point);
    // Admit the complete original packet first, including the operating
    // point's highest frame. Never use an incomplete file as a lower layer.
    with_packet(
        &item,
        DecoderBackend::Dav1d,
        |packet, item, mut expected| {
            let packet = if bytes == item.data.len() {
                packet
            } else {
                // Normalization may add a size to the final OBU only. Every
                // earlier boundary was checked on the input including sizes.
                let config = item.av1_config.ok_or(Invalid("missing av1C"))?;
                let end = config.len() - 4 + bytes;
                expected.prefix_layer = Some(layer);
                packet.get(..end).ok_or(Invalid("AV1 layer extent"))?
            };
            let mut selected = item.coded_view();
            (selected.width, selected.height) = size;
            let output = native::decode(
                packet,
                &selected,
                expected,
                threads,
                None,
                None,
                |picture| picture.render(true),
            )??;
            Ok(output.into_planar())
        },
    )
}

/// Decode with an explicit dav1d thread budget (1 to 64).
pub fn decode_with_threads(data: &[u8], threads: u32) -> Result<Image, DecodeError> {
    Ok(run(data, threads, false, None)?.into_rgb())
}

/// Decode an opaque primary picture to packed 16-bit RGB or RGBA words.
/// 10/12-bit inputs retain their precision. 8-bit samples expand to 10 bits.
/// Use [`with_decoded_planes`] and [`PlaneView::write_wide_rgb`] to reuse storage.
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
            if item.has_transform {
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
            with_coded(item, threads, None, |pic| {
                pic.view().to_avif_wide_rgb(format)
            })?
            .map_err(DecodeError::from)
        }
    }
}

/// Decode with one dav1d thread, preserving the source depth and chroma
/// sampling without color conversion or HDR tone mapping. Monochrome
/// pictures return just the luma plane. Each 10- or 12-bit sample occupies
/// the low bits of a little-endian `u16`.
pub fn decode_planar(data: &[u8]) -> Result<PlanarImage, DecodeError> {
    decode_planar_with_threads(data, 1)
}

/// Like [`decode_planar`], with an explicit decoder thread budget (1 to 64).
pub fn decode_planar_with_threads(data: &[u8], threads: u32) -> Result<PlanarImage, DecodeError> {
    Ok(run(data, threads, true, None)?.into_planar())
}

/// Decode into a reusable slice with one dav1d thread. The output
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

/// Decode with one dav1d thread and visit the validated picture once.
/// Rows borrow visible samples from dav1d, using native-endian `u16`
/// words for 10- and 12-bit samples. No color conversion or row packing is done.
/// With unwinding enabled, a panic in `f` resumes after decoder cleanup.
///
/// A borrowed row cannot outlive the visit.
///
/// ```compile_fail
/// let row = heif_avif::with_decoded_planes(&[], |view| view.row(0, 0));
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

#[derive(Clone, Copy)]
struct Av1Config {
    profile: u8,
    spatial_layer: Option<u8>,
    prefix_layer: Option<u8>,
    format: Format,
    chroma_position: u8,
}

fn run(
    data: &[u8],
    threads: u32,
    planar: bool,
    timing: Option<&mut native::Timing>,
) -> Result<native::Output, DecodeError> {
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
    if item.has_transform {
        return transform::render(data, item, threads, timing, None);
    }
    with_coded(item, threads, timing, |picture| picture.render(false))?
}

fn check_brand(data: &[u8]) -> Result<(), DecodeError> {
    use DecodeError::*;
    let ty = FileType::parse(data).map_err(|_| Invalid("file type"))?;
    // A sequence file can also carry a standalone AV1 primary in meta.
    // Resolve that item through pitm as usual, never seek into a track.
    if !matches!(&ty.major_brand, b"avif" | b"avis")
        && !ty.compatible_brands().any(|b| &b == b"avif")
    {
        // libheif can leave generic brands on derived images. A nested
        // overlay cannot claim MIAF. Verify the AV1 inputs in either case.
        if &ty.major_brand == b"mif1"
            && ty
                .compatible_brands()
                .any(|b| matches!(&b, b"miaf" | b"mif1"))
        {
            let index = ImageIndex::parse(data).map_err(Container)?;
            let id = index.primary_id();
            if index.item(id).is_some_and(|item| &item.kind == b"iovl") {
                // Avoid joining fragmented payloads twice just to classify
                // a file whose only coded images are AV1. In collections
                // with other codecs, check the primary graph specifically.
                let av1_only = index.images().any(|i| &i.kind == b"av01")
                    && index
                        .images()
                        .all(|i| matches!(&i.kind, b"av01" | b"grid" | b"iden" | b"iovl"));
                if av1_only || &index.overlay_image(id).map_err(Container)?.codec() == b"av01" {
                    return Ok(());
                }
            }
            if ty.compatible_brands().any(|b| &b == b"miaf")
                && index.item(id).is_some_and(|item| &item.kind == b"grid")
            {
                let mut tiles = index
                    .references()
                    .filter(|r| r.from == id && &r.kind == b"dimg")
                    .peekable();
                if tiles.peek().is_some()
                    && tiles.all(|r| index.item(r.to).is_some_and(|tile| &tile.kind == b"av01"))
                {
                    return Ok(());
                }
            }
        }
        return Err(Unsupported("brand"));
    }
    Ok(())
}

fn with_coded<T>(
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(native::Planes<'_>) -> T,
) -> Result<T, DecodeError> {
    with_packet(&item, DecoderBackend::Dav1d, |packet, item, expected| {
        native::decode(packet, item, expected, threads, timing, None, consume)
    })
}

fn iso_base<'a>(index: &ImageIndex<'a>) -> Result<heif_core::Grid<'a>, DecodeError> {
    index.iso_primary_grid().map_err(DecodeError::Container)
}

fn tile_format(item: &PrimaryItem<'_>) -> Result<Format, DecodeError> {
    config(item).map(|c| c.format)
}

fn with_tile<T>(
    item: &PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Planes<'_>) -> T,
) -> Result<T, DecodeError> {
    with_packet(item, DecoderBackend::Dav1d, |packet, item, expected| {
        native::decode(packet, item, expected, threads, timing, None, |picture| {
            consume(&picture)
        })
    })
}

fn config(item: &PrimaryItem<'_>) -> Result<Av1Config, DecodeError> {
    use DecodeError::*;
    if &item.kind != b"av01" {
        return Err(Unsupported("primary item type"));
    }
    if item.has_transform {
        return Err(Unsupported("transform"));
    }
    if item.width.checked_mul(item.height).ok_or(Limit)? > MAX_PIXELS {
        return Err(Limit);
    }
    let config = item.av1_config.ok_or(Invalid("missing av1C"))?;
    let expected = av1_config(config, Some(item))?;
    let format = expected.format;
    if item.pixel_depths.is_some_and(|depths| {
        depths.len() != format.plane_count() || depths.iter().any(|&d| d != format.bit_depth())
    }) {
        return Err(Unsupported("pixel depth"));
    }
    Ok(expected)
}

fn av1_config(config: &[u8], still: Option<&PrimaryItem<'_>>) -> Result<Av1Config, DecodeError> {
    use DecodeError::*;
    let (header, obus) = config
        .split_first_chunk::<4>()
        .ok_or(Invalid("short av1C"))?;
    // av1C carries the profile followed by high_bitdepth, twelve_bit,
    // monochrome and horizontal/vertical chroma subsampling flags.
    // All 12-bit layouts require AV1 Professional (profile 2).
    if header[0] != 0x81 {
        return Err(Unsupported("AV1 configuration"));
    }
    let profile = header[1] >> 5;
    let format = match (profile, header[2] & 0x7c) {
        (0 | 2, 0x1c) => Format::I400,
        (0 | 2, 0x5c) => Format::I400p10,
        (2, 0x7c) => Format::I400p12,
        (0, 0x0c) => Format::I420,
        (0, 0x4c) => Format::I420p10,
        (2, 0x6c) => Format::I420p12,
        // Colour in Professional profile below 12 bits implies 4:2:2.
        // Older writers omitted the horizontal flag. Require the actual
        // profile and sampling to agree in checked_planes in either case.
        (2, 0x08 | 0x00) => Format::I422,
        (2, 0x48 | 0x40) => Format::I422p10,
        (2, 0x68) => Format::I422p12,
        (1, 0) => Format::I444,
        (1, 0x40) => Format::I444p10,
        // At 12 bits the omitted horizontal flag is ambiguous. Only
        // recover 4:2:2 when both av1C and the coded item carry the same
        // independent 4:2:2 sequence header. checked_planes must agree.
        (2, 0x60)
            if header[2] == 0x60
                && header[3] == 0
                && still.is_some_and(|item| native::repeated_422p12_sequence(item, obus)) =>
        {
            Format::I422p12
        }
        (2, 0x60) => Format::I444p12,
        _ => return Err(Unsupported("AV1 configuration")),
    };
    // AV1 only signals a chroma position in the bitstream for 4:2:0.
    // Match libheif for other layouts, where these bits have no effect.
    let chroma_position = header[2] & 3;
    if format.chroma_id() == 1 && chroma_position == 3 {
        return Err(Invalid("reserved chroma position"));
    }
    Ok(Av1Config {
        profile,
        spatial_layer: still.and_then(|item| item.av1_spatial_layer),
        prefix_layer: None,
        format,
        chroma_position,
    })
}

fn with_packet<T>(
    item: &PrimaryItem<'_>,
    backend: DecoderBackend,
    decode: impl FnOnce(&[u8], &PrimaryItem<'_>, Av1Config) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    use DecodeError::*;
    let expected = config(item)?;
    let obus = &item.av1_config.ok_or(Invalid("missing av1C"))?[4..];
    // A non-default operating point can select a much smaller spatial
    // layer. Its ispe bounds each decoded surface in native::decode, not
    // the whole sequence. The global cap still applies to every header.
    // Only dav1d accepts such a selection and validates the point first.
    let packet = heif_core::av1::still_packet(
        obus,
        &item.data,
        (item.width, item.height),
        item.av1_operating_point.unwrap_or(0),
        u64::from(MAX_PIXELS),
    )
    .map_err(|e| match e {
        ItemError::Limit => Limit,
        ItemError::Unsupported(reason) => Unsupported(if backend == DecoderBackend::Dav1d {
            reason
        } else {
            "alternative decoder AV1 layers"
        }),
        other => Container(other),
    })?;
    decode(&packet, item, expected)
}

fn owned_frames(
    color: PrimaryItem<'_>,
    alpha: PrimaryItem<'_>,
    threads: u32,
    mut timing: Option<&mut native::Timing>,
) -> Result<(PlanarImage, PlanarImage), DecodeError> {
    let (color, spare) = with_packet(&color, DecoderBackend::Dav1d, |packet, item, expected| {
        native::owned::color(packet, item, expected, threads, timing.as_deref_mut())
    })?;
    let alpha = with_coded(alpha, threads, timing, |picture| {
        let view = picture.view();
        let view = if view.format().chroma_id() == 1 {
            view.luma()
        } else {
            view
        };
        if let Some(mut bytes) = spare.filter(|b| view.byte_len() == b.len()) {
            let info = view.copy_into(&mut bytes)?;
            Ok(PlanarImage {
                width: info.width,
                height: info.height,
                format: info.format,
                source_color: info.source_color,
                bytes,
            })
        } else {
            view.to_planar()
        }
    })??;
    Ok((color, alpha))
}

/// Instrumentation used only by the isolated benchmark worker.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    #[cfg(feature = "encode")]
    pub use super::encode_rgba::{run as encode_rgba, run_planar as encode_planar_with_alpha};
    #[cfg(feature = "encode")]
    pub use super::encoder::{
        run as encode, run_lossless as encode_lossless, run_planar as encode_planar,
        version as aom_version, version as encoder_version,
    };
    pub use super::native::{Output, Timing, version};
    pub use super::rgba::{
        run as decode_rgba, run_borrowed as with_decoded_alpha_planes,
        run_planar as decode_planar_with_alpha, run_planar_into as decode_planar_with_alpha_into,
    };
    pub use super::stages::{Stages, profile_hdr, profile_rgb8, profile_rgb8_threads};
    use super::{DecodeError, PlanarInfo, PlaneView};
    #[cfg(feature = "encode")]
    pub use heif_pixels::i420_kernel;

    pub use heif_pixels::color_kernel;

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
        timing: Option<&mut Timing>,
        f: impl FnOnce(PlaneView<'_>) -> T,
    ) -> Result<T, DecodeError> {
        super::grid::planar::visit(data, threads, timing, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_arguments() {
        for n in [0, 65] {
            assert_eq!(
                decode_with_threads(&[], n).unwrap_err(),
                DecodeError::Invalid("thread count")
            );
        }
        assert!(decode(b"not an image").is_err());
    }
}
