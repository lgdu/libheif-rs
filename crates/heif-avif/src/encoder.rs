// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{MAX_PIXELS, native::Timing};
use heif_pixels::{PixelError, rgb_to_i420};
use std::{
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
            Self::Packet => f.write_str("expected a single AV1 Main still-picture packet"),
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

unsafe extern "C" {
    fn heif_rs_av1(
        pixels: *mut u8,
        size: usize,
        w: u32,
        h: u32,
        quality: u32,
        threads: u32,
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
    out.result = mux::avif(payload, out.width, out.height);
}

pub fn run(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Vec<u8>, EncodeError> {
    use EncodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    if quality > 100 {
        return Err(Invalid("quality"));
    }
    if width == 0 || height == 0 {
        return Err(Invalid("dimensions"));
    }
    if width > 65535 || height > 65535 || width * height > MAX_PIXELS {
        return Err(Limit);
    }
    let mut pixels = rgb_to_i420(rgb, width, height)
        .map_err(|err| match err {
            PixelError::Limit => Limit,
            _ => Invalid("RGB8 buffer length"),
        })?
        .into_bytes();
    let mut state = Output {
        width,
        height,
        result: Err(Packet),
    };
    // SAFETY: the bridge checks storage dimensions and borrows the padded
    // I420 planes, output and optional timer until it destroys the codec.
    // No pointer escapes this call. The callback copies into an owned Vec.
    let status = unsafe {
        heif_rs_av1(
            pixels.as_mut_ptr(),
            pixels.len(),
            width,
            height,
            quality.into(),
            threads,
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
