// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{AlphaOptions, EncodeMode, Format, MAX_PIXELS, PlanarImage, native::Timing};
use heif_pixels::{ENCODE_COLOR, PixelError, prepare_planar, rgb_to_gbr, rgb_to_i420};
use std::{
    borrow::Cow,
    ffi::{c_int, c_void},
    fmt, ptr,
};

#[path = "../../native/gain_encode.rs"]
mod gain;
use Source as Input;
use encode_frame as encode_input;
pub use gain::{
    DerivedIsoGainMap, IsoAlphaGrid, IsoAlphaInput, IsoBase, IsoEncodeOptions, IsoGainInput,
    IsoGridOptions, IsoRgb10Input, derive_iso_gain_map, encode_iso_gain_map,
    encode_iso_gain_map_grids, encode_iso_gain_map_rgb10, encode_iso_gain_map_tiled,
    encode_iso_gain_map_with_alpha, encode_iso_gain_map_with_alpha_and_tile_workers,
    encode_iso_gain_map_with_presentation, encode_iso_gain_map_with_tile_workers,
};
fn storage_dimensions(w: u32, h: u32) -> Result<(u32, u32), EncodeError> {
    if w == 0 || h == 0 {
        return Err(EncodeError::Invalid("dimensions"));
    }
    if w > 65535 || h > 65535 || w * h > MAX_PIXELS {
        return Err(EncodeError::Limit);
    }
    Ok((w, h))
}

#[path = "../../native/grid_encode.rs"]
pub(crate) mod grid;
pub use grid::{
    GridEncodeOptions, encode_grid, encode_grid_planar, encode_grid_planar_with_alpha,
    encode_grid_rgba, encode_tiled_planar, encode_tiled_planar_with_alpha,
};
#[path = "../../native/hdr_encode.rs"]
mod hdr;
mod mux;
pub use mux::sequence_config;
#[path = "../../native/rgb_encode.rs"]
mod rgb_encode;
pub use rgb_encode::encode_with_downsampling;
#[path = "../../native/sequence_encode.rs"]
mod sequence_encode;
pub use sequence_encode::{
    EncoderBackend, EncoderChoice, SequenceEncoder, SequenceEncodingOptions,
    encode_planar_with_alpha_backends, encode_planar_with_backend,
};

/// Encode linear RGB16 as a limited-range BT.2020 AVIF (10-bit 4:2:0).
/// Lossless mode preserves the quantized YUV samples.
pub fn encode_hdr_with_threads(
    input: &crate::HdrImage,
    source: crate::HdrPrimaries,
    transfer: crate::HdrTransfer,
    mode: EncodeMode,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    encode_input(
        Input::Hdr(input, source, transfer, None),
        input.width,
        input.height,
        mode,
        threads,
        None,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    Invalid(&'static str),
    Limit,
    Codec,
    Packet,
    BackendUnavailable(EncoderBackend),
    BackendFailed(EncoderBackend),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BackendUnavailable(b) => write!(f, "{b:?} encoder unavailable"),
            Self::BackendFailed(b) => write!(f, "{b:?} encoder failed"),
            Self::Invalid(s) => write!(f, "invalid AVIF {s}"),
            Self::Limit => f.write_str("AVIF resource limit exceeded"),
            Self::Codec => f.write_str("libaom failed to encode the image"),
            Self::Packet => f.write_str("invalid AV1 encoder output"),
        }
    }
}
impl std::error::Error for EncodeError {}

/// Encode top-down packed RGB8 as a complete opaque 4:2:0 AVIF. Uses one
/// libaom thread, speed 6 and a lossy quality setting in 0..=100. Even at
/// quality 100, conversion and chroma subsampling can change RGB pixels.
pub fn encode(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, EncodeError> {
    encode_with_threads(rgb, width, height, quality, 1)
}

/// As [`encode`], with an explicit libaom thread budget of 1 to 64.
pub fn encode_with_threads(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    run(rgb, width, height, quality, threads, None)
}

/// Encode packed top-down RGB8 losslessly with one libaom thread. The
/// 4:4:4 identity matrix stores G, B and R without subsampling or rounding.
pub fn encode_lossless(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, EncodeError> {
    encode_lossless_with_threads(rgb, width, height, 1)
}

/// As [`encode_lossless`], with a libaom thread budget of 1 to 64.
pub fn encode_lossless_with_threads(
    rgb: &[u8],
    width: u32,
    height: u32,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    run_lossless(rgb, width, height, threads, None)
}

/// Encode tightly packed monochrome, 4:2:0, 4:2:2 or 4:4:4 planes at
/// 8, 10 or 12 bits with one libaom thread. Only Y is present for monochrome.
/// The source must use full-range NCLX 1/13/6. Store 10- or 12-bit samples
/// in the low bits of little-endian words with unused bits clear. Both
/// depths require a high-bit-depth libaom build, or [`EncodeError::Codec`]
/// is returned. [`EncodeMode::Lossless`] preserves the original plane samples.
/// For an exact RGB8 round trip use [`encode_lossless`].
pub fn encode_planar(image: &PlanarImage, mode: EncodeMode) -> Result<Vec<u8>, EncodeError> {
    encode_planar_with_threads(image, mode, 1)
}

/// Like [encode_planar_with_threads] for full-range 4:2:0 with a known
/// chroma location. The encoder signals the supplied site without moving
/// samples. AV1 supports Left and TopLeft. Other sites are rejected.
pub fn encode_planar_with_chroma_location(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
    location: heif_core::ChromaLocation,
) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR || image.format.chroma_id() != 1 {
        return Err(EncodeError::Invalid(
            "expected full-range 4:2:0 NCLX 1/13/6",
        ));
    }
    let code = match location {
        heif_core::ChromaLocation::Left => 1,
        heif_core::ChromaLocation::TopLeft => 2,
        _ => return Err(EncodeError::Invalid("unsupported AV1 chroma location")),
    };
    encode_frame(
        Source::Positioned(&image.bytes, image.format, code),
        image.width,
        image.height,
        mode,
        threads,
        None,
    )
}

/// As [`encode_planar`], with a libaom thread budget of 1 to 64.
pub fn encode_planar_with_threads(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR {
        return Err(EncodeError::Invalid("expected full-range NCLX 1/13/6"));
    }
    run_planar(
        &image.bytes,
        image.width,
        image.height,
        image.format,
        mode,
        threads,
        None,
    )
}

unsafe extern "C" {
    fn heif_rs_av1(
        pixels: *const u8,
        size: usize,
        w: u32,
        h: u32,
        quality: u32,
        threads: u32,
        depth: u32,
        chroma: u32,
        hdr_transfer: u32,
        position: u32,
        identity: c_int,
        alpha: c_int,
        lossless: c_int,
        controls: *const StillControls,
        packet: unsafe extern "C" fn(*mut c_void, *const u8, usize),
        state: *mut c_void,
        timing: *mut Timing,
    ) -> c_int;
    fn aom_codec_version_str() -> *const std::ffi::c_char;
}

pub fn version() -> &'static str {
    // SAFETY: libaom returns a static NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(aom_codec_version_str()) }
        .to_str()
        .unwrap_or("unknown")
}

// Native 4:4:4 is YUV. Only lossless RGB uses the identity matrix.
#[derive(Clone, Copy)]
enum Encoding {
    Hdr(u16),
    RgbLossy,
    Gbr(Format),
    Planar(Format),
}

impl Encoding {
    fn format(self) -> Format {
        match self {
            Self::RgbLossy => Format::I420,
            Self::Hdr(_) => Format::I420p10,
            Self::Gbr(format) | Self::Planar(format) => format,
        }
    }
}

struct Output {
    width: u32,
    height: u32,
    encoding: Encoding,
    position: u8,
    result: Result<Vec<u8>, EncodeError>,
}

unsafe extern "C" fn packet(state: *mut c_void, data: *const u8, size: usize) {
    // SAFETY: the synchronous bridge passes the exclusive Output from run.
    let out = unsafe { &mut *state.cast::<Output>() };
    if size > 256 << 20 {
        out.result = Err(EncodeError::Limit);
        return;
    }
    // SAFETY: the nonempty native frame stays valid until this callback returns.
    let payload = unsafe { std::slice::from_raw_parts(data, size) };
    out.result = mux::avif(payload, out.width, out.height, out.encoding, out.position);
}

enum Source<'a> {
    Hdr(
        &'a crate::HdrImage,
        crate::HdrPrimaries,
        crate::HdrTransfer,
        Option<IsoAlphaInput<'a>>,
    ),
    RgbStrided(&'a [u8], usize),
    Rgb(&'a [u8]),
    Rgb10(&'a [u8]),
    Rgba(&'a [u8]),
    Alpha(&'a [u8], Format, bool),
    Planar(&'a [u8], Format),
    Positioned(&'a [u8], Format, u8),
    HdrPlanar(&'a [u8], u16),
}

pub fn run(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_frame(
        Source::Rgb(rgb),
        width,
        height,
        EncodeMode::Lossy(quality),
        threads,
        timing,
    )
}

pub fn run_lossless(
    rgb: &[u8],
    width: u32,
    height: u32,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_frame(
        Source::Rgb(rgb),
        width,
        height,
        EncodeMode::Lossless,
        threads,
        timing,
    )
}

pub(super) fn encode_rgba_color(
    data: &[u8],
    width: u32,
    height: u32,
    options: AlphaOptions,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_frame(
        Source::Rgba(data),
        width,
        height,
        options.color,
        options.threads.unwrap_or(1),
        timing,
    )
}

pub(super) fn encode_alpha(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
    options: AlphaOptions,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_frame(
        Source::Alpha(
            data,
            format,
            options.color == EncodeMode::Lossless && options.alpha == EncodeMode::Lossless,
        ),
        width,
        height,
        options.alpha,
        options.threads.unwrap_or(1),
        timing,
    )
}

pub fn run_planar(
    data: &[u8],
    width: u32,
    height: u32,
    format: Format,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_frame(
        Source::Planar(data, format),
        width,
        height,
        mode,
        threads,
        timing,
    )
}

/// Encoder controls for the ABI adapter. The returned canonical item is
/// remuxed with the requested colour properties by the collection writer.
#[doc(hidden)]
#[repr(C)]
pub struct StillControls {
    pub primaries: u32,
    pub transfer: u32,
    pub matrix: u32,
    pub full_range: u32,
    pub speed: u32,
    pub tune: u32, // 0 auto, 1 PSNR, 2 SSIM, 3 IQ
    pub min_q: u32,
    pub max_q: u32,
    pub realtime: u32,
    pub auto_tiles: u32,
    pub intrabc: u32,
    pub cq: i32,
}

#[doc(hidden)]
pub fn encode_controlled(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
    alpha: bool,
    controls: &StillControls,
) -> Result<Vec<u8>, EncodeError> {
    let frame = if alpha {
        Source::Alpha(&image.bytes, image.format, false)
    } else {
        Source::Planar(&image.bytes, image.format)
    };
    encode_configured(
        frame,
        image.width,
        image.height,
        mode,
        threads,
        None,
        Some(controls),
    )
}

fn encode_frame(
    source: Source<'_>,
    width: u32,
    height: u32,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_configured(source, width, height, mode, threads, timing, None)
}

fn encode_configured(
    source: Source<'_>,
    width: u32,
    height: u32,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
    controls: Option<&StillControls>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    let quality = match mode {
        EncodeMode::Lossy(q) if q <= 100 => q,
        EncodeMode::Lossy(_) => return Err(Invalid("quality")),
        // libheif keeps its default quality when setting lossless. The
        // bridge also locks both quantizers to zero and enables lossless.
        EncodeMode::Lossless => 50,
    };
    storage_dimensions(width, height)?;
    let rgb_error = |err| match err {
        PixelError::Limit => Limit,
        _ => Invalid("RGB8 buffer length"),
    };
    // Upstream uses automatic PSNR tuning for alpha except when the
    // whole lossless image explicitly selected SSIM.
    let alpha = match source {
        Source::Alpha(_, _, true) => 2,
        Source::Alpha(_, _, false) => 1,
        _ => 0,
    };
    let position = if let Source::Positioned(_, _, code) = source {
        code
    } else {
        0
    };
    let (pixels, encoding) = match source {
        Source::Rgba(rgba) if mode == EncodeMode::Lossless => {
            let gbr =
                heif_pixels::rgba_to_gbr(rgba, width, height, width, height).map_err(rgb_error)?;
            (Cow::Owned(gbr), Encoding::Gbr(Format::I444))
        }
        Source::Rgba(rgba) => {
            let yuv = heif_pixels::rgba_to_i420(rgba, width, height).map_err(rgb_error)?;
            (Cow::Owned(yuv.into_bytes()), Encoding::RgbLossy)
        }
        Source::Rgb(rgb) if mode == EncodeMode::Lossless => {
            let gbr = rgb_to_gbr(rgb, width, height, width, height).map_err(rgb_error)?;
            (Cow::Owned(gbr), Encoding::Gbr(Format::I444))
        }
        Source::Rgb10(rgb) => {
            if mode != EncodeMode::Lossless {
                return Err(Invalid("RGB10 requires lossless coding"));
            }
            let gbr = heif_pixels::rgb10_to_gbr(rgb, width, height, width, height).map_err(
                |e| match e {
                    PixelError::Limit => Limit,
                    _ => Invalid("RGB10 samples"),
                },
            )?;
            (Cow::Owned(gbr), Encoding::Gbr(Format::I444p10))
        }
        Source::Hdr(image, source, transfer, coverage) => {
            let pixels = hdr::convert(
                image,
                source,
                transfer,
                coverage,
                width.next_multiple_of(2),
                height.next_multiple_of(2),
            )?;
            let code = match transfer {
                crate::HdrTransfer::Pq => 16,
                crate::HdrTransfer::Hlg => 18,
            };
            (Cow::Owned(pixels), Encoding::Hdr(code))
        }
        Source::RgbStrided(data, stride) => {
            let yuv =
                heif_pixels::rgb_to_i420_strided(data, width, height, stride).map_err(rgb_error)?;
            (Cow::Owned(yuv.into_bytes()), Encoding::RgbLossy)
        }
        Source::Rgb(rgb) => {
            // Preserve the original RGB8 path and its in-band-only NCLX.
            let yuv = rgb_to_i420(rgb, width, height).map_err(rgb_error)?;
            (Cow::Owned(yuv.into_bytes()), Encoding::RgbLossy)
        }
        Source::HdrPlanar(data, transfer) => {
            let yuv = prepare_planar(data, width, height, Format::I420p10, width, height).map_err(
                |err| match err {
                    PixelError::Limit => Limit,
                    _ => Invalid("planar samples"),
                },
            )?;
            (yuv, Encoding::Hdr(transfer))
        }
        Source::Planar(data, format)
        | Source::Positioned(data, format, _)
        | Source::Alpha(data, format, _) => {
            let yuv = prepare_planar(data, width, height, format, width, height).map_err(
                |err| match err {
                    PixelError::Limit => Limit,
                    _ => Invalid("planar samples"),
                },
            )?;
            (yuv, Encoding::Planar(format))
        }
    };
    let mut state = Output {
        width,
        height,
        encoding,
        position,
        result: Err(Packet),
    };
    let format = encoding.format();
    // SAFETY: the bridge checks storage dimensions and only reads the
    // input planes (no denoising). 10/12-bit samples have been validated and
    // converted to native words. All borrows end before the bridge returns.
    let status = unsafe {
        heif_rs_av1(
            pixels.as_ptr(),
            pixels.len(),
            width,
            height,
            quality.into(),
            threads,
            u32::from(format.bit_depth()),
            u32::from(format.chroma_id()),
            if let Encoding::Hdr(code) = encoding {
                u32::from(code)
            } else {
                0
            },
            u32::from(position),
            c_int::from(matches!(encoding, Encoding::Gbr(_))),
            alpha,
            c_int::from(mode == EncodeMode::Lossless),
            controls.map_or(ptr::null(), ptr::from_ref),
            packet,
            ptr::from_mut(&mut state).cast(),
            timing.map_or(ptr::null_mut(), ptr::from_mut),
        )
    };
    if status != 0 {
        return Err(Codec);
    }
    state.result
}
