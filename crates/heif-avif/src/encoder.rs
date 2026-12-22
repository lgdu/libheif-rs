// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{EncodeMode, Format, MAX_PIXELS, PlanarImage, native::Timing};
use heif_pixels::{ENCODE_COLOR, PixelError, prepare_420, rgb_to_gbr, rgb_to_i420};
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
            Self::Invalid(s) => write!(f, "invalid AVIF {s}"),
            Self::Limit => f.write_str("AVIF resource limit exceeded"),
            Self::Codec => f.write_str("libaom failed to encode the image"),
            Self::Packet => f.write_str("expected a single AV1 still-picture packet"),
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
    run_lossless(rgb, width, height, 1, None)
}

/// Encode tightly packed 8- or 10-bit 4:2:0 with one libaom thread.
/// The source must use full-range NCLX 1/13/6 and little-endian words
/// for 10-bit samples. [`EncodeMode::Lossless`] preserves the original
/// Y, U and V samples. For an exact RGB8 round trip use [`encode_lossless`].
pub fn encode_planar(image: &PlanarImage, mode: EncodeMode) -> Result<Vec<u8>, EncodeError> {
    if image.source_color != ENCODE_COLOR {
        return Err(EncodeError::Invalid("expected full-range NCLX 1/13/6"));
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

unsafe extern "C" {
    fn heif_rs_av1(
        pixels: *const u8,
        size: usize,
        w: u32,
        h: u32,
        quality: u32,
        threads: u32,
        depth: u32,
        identity: c_int,
        lossless: c_int,
        packet: unsafe extern "C" fn(*mut c_void, *const u8, usize),
        state: *mut c_void,
        timing: *mut Timing,
    ) -> c_int;
    #[cfg(feature = "bench")]
    fn aom_codec_version_str() -> *const std::ffi::c_char;
}

#[cfg(feature = "bench")]
pub fn version() -> &'static str {
    // SAFETY: libaom returns a static NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(aom_codec_version_str()) }
        .to_str()
        .unwrap_or("unknown")
}

struct Output {
    width: u32,
    height: u32,
    format: Format,
    explicit_color: bool,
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
    out.result = mux::avif(
        payload,
        out.width,
        out.height,
        out.format,
        out.explicit_color,
    );
}

enum Source<'a> {
    Rgb(&'a [u8]),
    Planar(&'a [u8], Format),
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

fn encode_frame(
    source: Source<'_>,
    width: u32,
    height: u32,
    mode: EncodeMode,
    threads: u32,
    timing: Option<&mut Timing>,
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
    if width == 0 || height == 0 {
        return Err(Invalid("dimensions"));
    }
    if width > 65535 || height > 65535 || width * height > MAX_PIXELS {
        return Err(Limit);
    }
    let rgb_error = |err| match err {
        PixelError::Limit => Limit,
        _ => Invalid("RGB8 buffer length"),
    };
    let (pixels, format, explicit_color) = match source {
        Source::Rgb(rgb) if mode == EncodeMode::Lossless => {
            let gbr = rgb_to_gbr(rgb, width, height, width, height).map_err(rgb_error)?;
            (Cow::Owned(gbr), Format::I444, true)
        }
        Source::Rgb(rgb) => {
            // Preserve the original RGB8 path and its in-band-only NCLX.
            let yuv = rgb_to_i420(rgb, width, height).map_err(rgb_error)?;
            (Cow::Owned(yuv.into_bytes()), Format::I420, false)
        }
        Source::Planar(data, format) => {
            if !matches!(format, Format::I420 | Format::I420p10) {
                return Err(Invalid("expected 8- or 10-bit 4:2:0"));
            }
            let yuv =
                prepare_420(data, width, height, format, width, height).map_err(
                    |err| match err {
                        PixelError::Limit => Limit,
                        _ => Invalid("4:2:0 samples"),
                    },
                )?;
            (yuv, format, true)
        }
    };
    let mut state = Output {
        width,
        height,
        format,
        explicit_color,
        result: Err(Packet),
    };
    // SAFETY: the bridge checks storage dimensions and only reads the
    // input planes (no denoising). 10-bit samples have been validated and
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
            c_int::from(format == Format::I444),
            c_int::from(mode == EncodeMode::Lossless),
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
