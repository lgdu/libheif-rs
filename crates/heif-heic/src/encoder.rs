// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{AlphaOptions, EncodeMode, Format, MAX_PIXELS, PlanarImage, native::Timing};
use heif_pixels::{
    ENCODE_COLOR, PixelError, pad_luma, prepare_planar, rgb_to_gbr, rgb_to_i420_padded,
};
use std::{
    borrow::Cow,
    ffi::{c_int, c_void},
    fmt, ptr,
};

#[path = "../../native/gain_encode.rs"]
mod gain;
pub use gain::{
    DerivedIsoGainMap, IsoAlphaGrid, IsoAlphaInput, IsoBase, IsoEncodeOptions, IsoGainInput,
    IsoGridOptions, IsoRgb10Input, derive_iso_gain_map, encode_iso_gain_map,
    encode_iso_gain_map_grids, encode_iso_gain_map_rgb10, encode_iso_gain_map_tiled,
    encode_iso_gain_map_with_alpha, encode_iso_gain_map_with_alpha_and_tile_workers,
    encode_iso_gain_map_with_presentation, encode_iso_gain_map_with_tile_workers,
};
#[path = "../../native/grid_encode.rs"]
pub(crate) mod grid;
pub use grid::{
    GridEncodeOptions, encode_grid, encode_grid_planar, encode_grid_planar_with_alpha,
    encode_grid_rgba, encode_tiled_planar, encode_tiled_planar_with_alpha,
};
#[path = "../../native/hdr_encode.rs"]
mod hdr;
mod in_place;
mod mux;
pub use mux::sequence_config;
#[path = "../../native/rgb_encode.rs"]
mod rgb_encode;
pub use rgb_encode::encode_with_downsampling;
#[path = "../../native/sequence_encode.rs"]
mod sequence_encode;
pub use sequence_encode::{
    EncoderBackend, EncoderChoice, HevcGopOptions, SequenceEncoder, SequenceEncodingOptions,
    encode_planar_with_alpha_backends, encode_planar_with_backend,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    Invalid(&'static str),
    /// No compatible x265 backend is available at this bit depth.
    UnsupportedBitDepth(u8),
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
            Self::Invalid(s) => write!(f, "invalid HEIC {s}"),
            Self::UnsupportedBitDepth(depth) => {
                write!(f, "no compatible {depth}-bit x265 encoder available")
            }
            Self::Limit => f.write_str("HEIC resource limit exceeded"),
            Self::Codec => f.write_str("x265 failed to encode the image"),
            Self::Packet => f.write_str("invalid HEVC encoder output"),
        }
    }
}
impl std::error::Error for EncodeError {}

/// Encode tightly packed, top-down RGB8 as an opaque HEIC still picture.
/// Uses 8-bit full-range 4:2:0, the x265 medium preset and one frame thread.
/// Quality is lossy in 0..=100. Each dimension must be in 1..=65535 and
/// the even, at least 64×64 padded image must fit within [MAX_PIXELS].
/// With x265 build 199 (3.5) or newer, the shorter visible side selects
/// coding tree units of 16, 32 or 64 pixels as in libheif. Older builds
/// keep 64 for all sizes and can produce different files for small images.
pub fn encode(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, EncodeError> {
    encode_with_threads(rgb, width, height, quality, 1)
}

/// As [encode], with a thread budget from 1 through 64. One frame thread
/// is requested and the remaining budget is passed to the x265 worker pool.
pub fn encode_with_threads(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    run(rgb, width, height, quality, threads, None)
}

/// Encode display-oriented linear RGB16 as one 10-bit BT.2020 HEIC image
/// with PQ or HLG transfer and a thread budget of 1 to 64. The source
/// primaries describe the supplied RGB values. Both the HEVC stream and
/// the container signal limited-range BT.2020 non-constant-luminance YCbCr.
///
/// Conversion follows [`crate::HdrImage::to_bt2020_10bit`]. Chroma is
/// averaged over centred 2×2 blocks before quantization. [`EncodeMode::Lossless`]
/// preserves the resulting 4:2:0 samples. RGB conversion, quantization and
/// chroma subsampling can still change the source pixels. The file contains
/// a single HDR rendition, without an SDR alternate or gain map.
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

/// Encode full-range monochrome, 4:2:0, 4:2:2 or 4:4:4 with NCLX 1/13/6
/// and a one-thread budget. Provide tightly packed Y, then U and V if
/// present. Use bytes for 8-bit samples and the low bits of little-endian
/// words for 10- or 12-bit samples. Chroma sizes round up on subsampled axes.
/// For RGB identity coding see [`encode_lossless`].
/// Missing x265 depth support returns [`EncodeError::UnsupportedBitDepth`].
/// [`EncodeMode::Lossless`] preserves every source sample. Lossy quality
/// is in 0..=100. Dimensions and padding limits are as in [`encode`].
pub fn encode_planar(image: &PlanarImage, mode: EncodeMode) -> Result<Vec<u8>, EncodeError> {
    encode_planar_with_threads(image, mode, 1)
}

/// Like [encode_planar_with_threads] for full-range 4:2:0 with a known
/// chroma location. The encoder signals the supplied site without moving
/// samples. HEVC signals the same location for both fields in the SPS VUI.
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
    let code = location as u8 + 1;
    encode_input(
        Input::Positioned(&image.bytes, image.format, code),
        image.width,
        image.height,
        mode,
        threads,
        None,
    )
}

/// As [`encode_planar`], with an x265 thread budget of 1 to 64.
/// One frame thread is requested, with the remainder for the worker pool.
pub fn encode_planar_with_threads(
    image: &PlanarImage,
    mode: EncodeMode,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR {
        return Err(EncodeError::Invalid("color profile"));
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

/// Minimum total capacity in bytes for [`encode_planar_in_place`].
/// This calculation does not query local x265 support.
/// The encoder rounds each side up to an even size of at least 64.
/// Reserve this capacity but fill only the tightly packed visible planes.
pub fn planar_input_capacity(
    width: u32,
    height: u32,
    format: Format,
) -> Result<usize, EncodeError> {
    let (w, h) = storage_dimensions(width, height)?;
    Ok(in_place::capacity(w, h, format))
}

/// Encode the same input as [`encode_planar`] using its spare capacity
/// to replicate edges without allocating a second input frame.
///
/// Allocate at least [`planar_input_capacity`] bytes of capacity before
/// filling the image. A 10- or 12-bit buffer must start on a two-byte boundary.
/// Validation errors, insufficient capacity and a missing x265 bit depth leave
/// the image untouched. Once validation succeeds, this consumes the samples even if
/// encoding fails or no padding was needed. On return, `image.bytes` is
/// empty and retains its allocation for reuse. The metadata is unchanged.
pub fn encode_planar_in_place(
    image: &mut PlanarImage,
    mode: EncodeMode,
) -> Result<Vec<u8>, EncodeError> {
    encode_planar_in_place_with_threads(image, mode, 1)
}

/// As [`encode_planar_in_place`], with the x265 thread budget described
/// by [`encode_planar_with_threads`]. A budget outside 1 to 64 leaves
/// the input untouched.
pub fn encode_planar_in_place_with_threads(
    image: &mut PlanarImage,
    mode: EncodeMode,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR {
        return Err(EncodeError::Invalid("color profile"));
    }
    run_planar_in_place(
        &mut image.bytes,
        image.width,
        image.height,
        image.format,
        mode,
        threads,
        None,
    )
}

/// Preserve every byte of a tightly packed RGB8 image using full-range
/// identity-matrix 4:4:4 (G, B, R) and a one-thread budget.
/// Dimensions follow [`encode`].
pub fn encode_lossless(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, EncodeError> {
    encode_lossless_with_threads(rgb, width, height, 1)
}

/// As [`encode_lossless`], with the x265 thread budget of 1 to 64
/// described by [`encode_with_threads`].
pub fn encode_lossless_with_threads(
    rgb: &[u8],
    width: u32,
    height: u32,
    threads: u32,
) -> Result<Vec<u8>, EncodeError> {
    run_lossless(rgb, width, height, threads, None)
}

#[repr(C)]
struct Options {
    width: u32,
    height: u32,
    quality: u32,
    threads: u32,
    depth: u32,
    chroma: u32,
    lossless: u32,
    identity: u32,
    alpha: u32,
    hdr_transfer: u32,
    chroma_location: u32,
}

#[repr(C)]
struct Nal {
    data: *const u8,
    size: usize,
}

unsafe extern "C" {
    fn heif_rs_x265_api(depth: u32, timing: *mut Timing) -> *const c_void;
    fn heif_rs_x265(
        api: *const c_void,
        y: *const u8,
        y_size: usize,
        uv: *const u8,
        uv_size: usize,
        options: *const Options,
        controls: *const StillControls,
        packet: unsafe extern "C" fn(*mut c_void, *const Nal, usize, c_int),
        output: *mut c_void,
        timing: *mut Timing,
    ) -> c_int;
    fn heif_rs_x265_version() -> *const std::ffi::c_char;
}

pub fn version() -> &'static str {
    // SAFETY: x265 returns a static NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(heif_rs_x265_version()) }
        .to_str()
        .unwrap_or("unknown")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    // Preserve the original RGB8 lossy file layout without colr.
    Implicit,
    Planar,
    Identity,
    Hdr(u16),
}

struct Output {
    width: u32,
    height: u32,
    format: Format,
    color: Color,
    scratch: Option<Vec<u8>>,
    result: Result<Vec<u8>, EncodeError>,
}

unsafe extern "C" fn packet(
    state: *mut c_void,
    nals: *const Nal,
    count: usize,
    release_input: c_int,
) {
    // SAFETY: the bridge calls this synchronously with run's exclusive Output.
    let out = unsafe { &mut *state.cast::<Output>() };
    let mut units: [&[u8]; 64] = [&[]; 64];
    if nals.is_null() || count == 0 || count > units.len() {
        return;
    }
    // SAFETY: the bridge supplies count initialized descriptors on its stack.
    let descriptors = unsafe { std::slice::from_raw_parts(nals, count) };
    let mut budget = 256usize << 20;
    for (dst, nal) in units.iter_mut().zip(descriptors) {
        if nal.data.is_null() || nal.size < 3 {
            return;
        }
        let Some(left) = budget.checked_sub(nal.size) else {
            out.result = Err(EncodeError::Limit);
            return;
        };
        budget = left;
        // SAFETY: each payload is readable until the next native encode or
        // close. mux copies it into owned storage before returning to C.
        *dst = unsafe { std::slice::from_raw_parts(nal.data, nal.size) };
    }
    // In copy mode the bridge can relinquish the input when the sole
    // picture is complete. The NAL payloads belong to the encoder.
    if release_input != 0 {
        drop(out.scratch.take());
    }
    out.result = mux::heic(
        &units[..count],
        out.width,
        out.height,
        out.format,
        out.color,
    );
}

// Called after validating the 16-bit input dimension bound.
fn padded(n: u32) -> u32 {
    n.max(64).next_multiple_of(2)
}

fn storage_dimensions(width: u32, height: u32) -> Result<(u32, u32), EncodeError> {
    if width == 0 || height == 0 {
        return Err(EncodeError::Invalid("dimensions"));
    }
    if width > 65535 || height > 65535 {
        return Err(EncodeError::Limit);
    }
    let (w, h) = (padded(width), padded(height));
    if u64::from(w) * u64::from(h) > u64::from(MAX_PIXELS) {
        return Err(EncodeError::Limit);
    }
    Ok((w, h))
}

enum Input<'a> {
    Rgb(&'a [u8]),
    Rgb10(&'a [u8]),
    RgbStrided(&'a [u8], usize),
    Hdr(
        &'a crate::HdrImage,
        crate::HdrPrimaries,
        crate::HdrTransfer,
        Option<IsoAlphaInput<'a>>,
    ),
    Rgba(&'a [u8]),
    Alpha(&'a [u8], Format),
    Planar(&'a [u8], Format),
    Positioned(&'a [u8], Format, u8),
    HdrPlanar(&'a [u8], u16),
    InPlace(&'a mut Vec<u8>, Format),
}

pub fn run(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_input(
        Input::Rgb(rgb),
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
    encode_input(
        Input::Rgb(rgb),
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
    encode_input(
        Input::Rgba(data),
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
    encode_input(
        Input::Alpha(data, format),
        width,
        height,
        options.alpha,
        options.threads.unwrap_or(0),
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
    encode_input(
        Input::Planar(data, format),
        width,
        height,
        mode,
        threads,
        timing,
    )
}

pub fn run_planar_in_place(
    data: &mut Vec<u8>,
    width: u32,
    height: u32,
    format: Format,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_input(
        Input::InPlace(data, format),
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
    pub preset: u32,
    pub tune: u32,
    pub tu_depth: u32,
    pub complexity: u32,
    pub log_level: i32,
    pub frame_threads: u32,
    pub pools: i32,
    pub rd: i32,
    pub crf: f64,
    pub aspect_h: u32,
    pub aspect_v: u32,
    pub omit_color_description: u32,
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
        Input::Alpha(&image.bytes, image.format)
    } else {
        Input::Planar(&image.bytes, image.format)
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

fn encode_input(
    input: Input<'_>,
    width: u32,
    height: u32,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    encode_configured(input, width, height, mode, threads, timing, None)
}

fn encode_configured(
    mut input: Input<'_>,
    width: u32,
    height: u32,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
    controls: Option<&StillControls>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    // Zero is an internal sentinel for libheif's fresh x265 alpha encoder.
    // All public thread budgets, including explicit RGBA budgets, start at 1.
    if threads > 64 || (threads == 0 && !matches!(input, Input::Alpha(..))) {
        return Err(Invalid("thread count"));
    }
    let quality = match mode {
        EncodeMode::Lossy(q) if q <= 100 => u32::from(q),
        EncodeMode::Lossy(_) => return Err(Invalid("quality")),
        // The plugin leaves its default quality in place and sets bLossless.
        EncodeMode::Lossless => 50,
    };
    let (w, h) = storage_dimensions(width, height)?;
    let depth = match &input {
        Input::Rgb(_) | Input::RgbStrided(..) | Input::Rgba(_) => 8,
        Input::Hdr(..) | Input::HdrPlanar(..) | Input::Rgb10(_) => 10,
        Input::Planar(_, format)
        | Input::Positioned(_, format, _)
        | Input::InPlace(_, format)
        | Input::Alpha(_, format) => format.bit_depth(),
    };
    let timer = timing.map_or(ptr::null_mut(), ptr::from_mut);
    // SAFETY: the optional timer remains exclusively borrowed across both
    // calls. The bridge checks the depth and ABI of x265's dispatch table.
    let api = unsafe { heif_rs_x265_api(depth.into(), timer) };
    if api.is_null() {
        return Err(UnsupportedBitDepth(depth));
    }
    let lossless = mode == EncodeMode::Lossless;
    // An odd side grows by one above the 64-pixel storage minimum. Borrow
    // chroma if every growing axis is subsampled (or there is only luma).
    // Realignment and endian conversion already require a full copy.
    let luma_only = width >= 63
        && height >= 63
        && (w, h) != (width, height)
        && matches!(&input, Input::Planar(data, format) if {
            let native = format.bytes_per_sample() == 1
                || cfg!(target_endian = "little") && data.as_ptr().align_offset(2) == 0;
            native
                && (format.plane_count() == 1
                    || (w == width || format.chroma_divisor() == 2)
                        && (h == height || format.chroma_divisor_y() == 2))
        });
    let (sw, sh) = if luma_only { (width, height) } else { (w, h) };
    let alpha = matches!(input, Input::Alpha(..));
    let chroma_location = if let Input::Positioned(_, _, code) = input {
        u32::from(code)
    } else {
        0
    };
    let (format, color, pixels) = match &mut input {
        Input::Hdr(image, source, transfer, coverage) => {
            let signal = match transfer {
                crate::HdrTransfer::Pq => 16,
                crate::HdrTransfer::Hlg => 18,
            };
            let frame = hdr::convert(image, *source, *transfer, *coverage, w, h)?;
            (Format::I420p10, Color::Hdr(signal), Ok(Cow::Owned(frame)))
        }
        Input::HdrPlanar(data, transfer) => (
            Format::I420p10,
            Color::Hdr(*transfer),
            prepare_planar(data, width, height, Format::I420p10, w, h),
        ),
        Input::InPlace(data, format) => {
            in_place::expand(data, width, height, *format, (w, h))?;
            (*format, Color::Planar, Ok(Cow::Borrowed(data.as_slice())))
        }
        Input::Planar(data, format)
        | Input::Positioned(data, format, _)
        | Input::Alpha(data, format) => (
            *format,
            Color::Planar,
            prepare_planar(data, width, height, *format, sw, sh),
        ),
        Input::Rgba(data) if lossless => (
            Format::I444,
            Color::Identity,
            heif_pixels::rgba_to_gbr(data, width, height, w, h).map(Cow::Owned),
        ),
        Input::Rgba(data) => (
            Format::I420,
            Color::Implicit,
            heif_pixels::rgba_to_i420_padded(data, width, height, w, h)
                .map(|picture| Cow::Owned(picture.into_bytes())),
        ),
        Input::RgbStrided(data, stride) => {
            // Only full even SDR tiles can avoid both padding and a staging copy.
            if lossless || (width, height) != (w, h) {
                return Err(Invalid("strided tile layout"));
            }
            (
                Format::I420,
                Color::Implicit,
                heif_pixels::rgb_to_i420_strided(data, w, h, *stride)
                    .map(|picture| Cow::Owned(picture.into_bytes())),
            )
        }
        Input::Rgb(data) if lossless => (
            Format::I444,
            Color::Identity,
            rgb_to_gbr(data, width, height, w, h).map(Cow::Owned),
        ),
        Input::Rgb10(data) => {
            if !lossless {
                return Err(Invalid("RGB10 requires lossless coding"));
            }
            (
                Format::I444p10,
                Color::Identity,
                heif_pixels::rgb10_to_gbr(data, width, height, w, h).map(Cow::Owned),
            )
        }
        Input::Rgb(data) => (
            Format::I420,
            Color::Implicit,
            rgb_to_i420_padded(data, width, height, w, h)
                .map(|picture| Cow::Owned(picture.into_bytes())),
        ),
    };
    let input_error = |err| match err {
        PixelError::Limit => Limit,
        _ if color == Color::Planar => Invalid("planar samples"),
        _ if color == Color::Identity && depth == 10 => Invalid("RGB10 samples"),
        _ => Invalid("RGB8 buffer length"),
    };
    let pixels = pixels.map_err(input_error)?;
    let options = Options {
        width,
        height,
        quality,
        threads,
        depth: depth.into(),
        chroma: format.chroma_id().into(),
        lossless: lossless.into(),
        identity: (color == Color::Identity).into(),
        alpha: alpha.into(),
        chroma_location,
        hdr_transfer: match color {
            Color::Hdr(transfer) => u32::from(transfer),
            _ => 0,
        },
    };
    let mut state = Output {
        width,
        height,
        format,
        color,
        scratch: None,
        result: Err(Packet),
    };
    let split = sw as usize * sh as usize * format.bytes_per_sample();
    let (y, uv) = if luma_only {
        let padded = pad_luma(&pixels, width, height, format).map_err(input_error)?;
        (state.scratch.insert(padded).as_slice(), &pixels[split..])
    } else {
        let packed = match pixels {
            Cow::Borrowed(data) => data,
            Cow::Owned(data) => state.scratch.insert(data).as_slice(),
        };
        packed.split_at(split)
    };
    let (y_ptr, y_size, uv_ptr, uv_size) = (y.as_ptr(), y.len(), uv.as_ptr(), uv.len());
    // SAFETY: x265 owns the live dispatch table returned above. The adapter
    // checks the packed layout and only reads the input.
    // No Rust slices into scratch survive the call boundary. Options, caller
    // input and state live through encoder_close. Only the synchronous callback
    // may release scratch earlier, after the adapter guarantees no further use.
    let status = unsafe {
        heif_rs_x265(
            api,
            y_ptr,
            y_size,
            uv_ptr,
            uv_size,
            &options,
            controls.map_or(ptr::null(), ptr::from_ref),
            packet,
            ptr::from_mut(&mut state).cast(),
            timer,
        )
    };
    if let Input::InPlace(data, _) = input {
        data.clear();
    }
    if status != 0 {
        return Err(Codec);
    }
    state.result
}
