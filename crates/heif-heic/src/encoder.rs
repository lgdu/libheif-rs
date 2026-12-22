// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{MAX_PIXELS, native::Timing};
use heif_pixels::{PixelError, rgb_to_i420_padded};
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

#[repr(C)]
struct Nal {
    data: *const u8,
    size: usize,
}

unsafe extern "C" {
    fn heif_rs_x265(
        pixels: *mut u8,
        size: usize,
        w: u32,
        h: u32,
        quality: u32,
        threads: u32,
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
    out.result = mux::heic(&units[..count], out.width, out.height);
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
    if width > 65535
        || height > 65535
        || u64::from(padded(width)) * u64::from(padded(height)) > u64::from(MAX_PIXELS)
    {
        return Err(Limit);
    }
    let mut pixels = rgb_to_i420_padded(rgb, width, height, padded(width), padded(height))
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
    // SAFETY: the C adapter checks the packed I420 layout. All borrowed
    // buffers, the optional timer and the callback state outlive the encoder.
    let status = unsafe {
        heif_rs_x265(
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
