// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{EncodeMode, Format, MAX_PIXELS, PlanarImage, hevc::chroma_id, native::Timing};
use heif_pixels::{
    ENCODE_COLOR, PixelError, pad_luma, prepare_420, rgb_to_gbr, rgb_to_i420_padded,
};
use std::{
    borrow::Cow,
    ffi::{c_int, c_void},
    fmt, ptr,
};

mod mux;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    Invalid(&'static str),
    Limit,
    Codec,
    Packet,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "invalid HEIC {s}"),
            Self::Limit => f.write_str("HEIC resource limit exceeded"),
            Self::Codec => f.write_str("x265 failed to encode the image"),
            Self::Packet => f.write_str("invalid HEVC still-picture output"),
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

/// Encode full-range 4:2:0 Y, U, V planes with NCLX 1/13/6.
/// Supports 8-bit samples or 10-bit samples in little-endian words.
/// [`EncodeMode::Lossless`] preserves every source sample. Lossy quality
/// is in 0..=100. Dimensions and padding limits are as in [`encode`].
pub fn encode_planar(image: &PlanarImage, mode: EncodeMode) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR {
        return Err(EncodeError::Invalid("color profile"));
    }
    run_planar(
        &image.bytes,
        image.width,
        image.height,
        image.format,
        mode,
        1,
        None,
    )
}

/// Preserve every byte of a tightly packed RGB8 image using full-range
/// identity-matrix 4:4:4 (G, B, R). Dimensions follow [`encode`].
pub fn encode_lossless(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, EncodeError> {
    run_lossless(rgb, width, height, 1, None)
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
}

#[repr(C)]
struct Nal {
    data: *const u8,
    size: usize,
}

unsafe extern "C" {
    fn heif_rs_x265(
        y: *const u8,
        y_size: usize,
        uv: *const u8,
        uv_size: usize,
        options: *const Options,
        packet: unsafe extern "C" fn(*mut c_void, *const Nal, usize),
        output: *mut c_void,
        timing: *mut Timing,
    ) -> c_int;
    #[cfg(feature = "bench")]
    fn heif_rs_x265_version() -> *const std::ffi::c_char;
}

#[cfg(feature = "bench")]
pub fn version() -> &'static str {
    // SAFETY: x265 returns a static NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(heif_rs_x265_version()) }
        .to_str()
        .unwrap_or("unknown")
}

struct Output {
    width: u32,
    height: u32,
    format: Format,
    write_color: bool,
    result: Result<Vec<u8>, EncodeError>,
}

unsafe extern "C" fn packet(state: *mut c_void, nals: *const Nal, count: usize) {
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
    out.result = mux::heic(
        &units[..count],
        out.width,
        out.height,
        out.format,
        out.write_color,
    );
}

// Called after validating the 16-bit input dimension bound.
fn padded(n: u32) -> u32 {
    n.max(64).next_multiple_of(2)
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
        rgb,
        width,
        height,
        None,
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
        rgb,
        width,
        height,
        None,
        EncodeMode::Lossless,
        threads,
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
    encode_input(data, width, height, Some(format), mode, threads, timing)
}

fn encode_input(
    data: &[u8],
    width: u32,
    height: u32,
    planar: Option<Format>,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    let quality = match mode {
        EncodeMode::Lossy(q) if q <= 100 => u32::from(q),
        EncodeMode::Lossy(_) => return Err(Invalid("quality")),
        // The plugin leaves its default quality in place and sets bLossless.
        EncodeMode::Lossless => 50,
    };
    if width == 0 || height == 0 {
        return Err(Invalid("dimensions"));
    }
    if width > 65535
        || height > 65535
        || u64::from(padded(width)) * u64::from(padded(height)) > u64::from(MAX_PIXELS)
    {
        return Err(Limit);
    }
    let (w, h) = (padded(width), padded(height));
    let lossless = mode == EncodeMode::Lossless;
    // Rounding odd dimensions up to even leaves ceil-sized U and V intact.
    // When either side is smaller than 63, x265's 64-pixel minimum also
    // grows chroma. Realignment or endian conversion also needs a full copy.
    let luma_only = planar.is_some()
        && width >= 63
        && height >= 63
        && (width | height) & 1 != 0
        && (planar == Some(Format::I420)
            || cfg!(target_endian = "little") && data.as_ptr().align_offset(2) == 0);
    let (sw, sh) = if luma_only { (width, height) } else { (w, h) };
    let (format, pixels) = match planar {
        Some(format @ (Format::I420 | Format::I420p10)) => {
            (format, prepare_420(data, width, height, format, sw, sh))
        }
        Some(_) => return Err(Invalid("planar format")),
        None if lossless => (
            Format::I444,
            rgb_to_gbr(data, width, height, w, h).map(Cow::Owned),
        ),
        None => (
            Format::I420,
            rgb_to_i420_padded(data, width, height, w, h)
                .map(|picture| Cow::Owned(picture.into_bytes())),
        ),
    };
    let input_error = |err| match err {
        PixelError::Limit => Limit,
        _ if planar.is_some() => Invalid("planar samples"),
        _ => Invalid("RGB8 buffer length"),
    };
    let pixels = pixels.map_err(input_error)?;
    let (y, uv) = pixels.split_at(sw as usize * sh as usize * format.bytes_per_sample());
    let padded_y;
    let y = if luma_only {
        padded_y = pad_luma(&pixels, width, height, format).map_err(input_error)?;
        padded_y.as_slice()
    } else {
        y
    };
    let options = Options {
        width,
        height,
        quality,
        threads,
        depth: format.bit_depth().into(),
        chroma: chroma_id(format),
        lossless: lossless.into(),
    };
    let mut state = Output {
        width,
        height,
        format,
        // Preserve the original RGB8 lossy file layout without colr.
        write_color: planar.is_some() || lossless,
        result: Err(Packet),
    };
    // SAFETY: the C adapter checks the packed layout. x265 only reads the
    // input. Its storage, options and callback state outlive encoder_close.
    let status = unsafe {
        heif_rs_x265(
            y.as_ptr(),
            y.len(),
            uv.as_ptr(),
            uv.len(),
            &options,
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
