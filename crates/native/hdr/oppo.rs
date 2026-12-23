// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit OPPO local HDR reconstruction using the indexed JPEG and
//! parameters in the same HEIC. Retained source JPEGs are not inputs.
use super::{Container, Invalid, Result, RgbGainMap, Unsupported, rgb};
use crate::{DecodeError, HdrImage, MAX_PIXELS, check_brand};
use heif_core::{ImageIndex, OppoGainMap};
use std::ffi::{c_int, c_ulong, c_void};

type Handle = *mut c_void;
unsafe extern "C" {
    fn tjInitDecompress() -> Handle;
    fn tjDestroy(handle: Handle) -> c_int;
    fn tjDecompressHeader3(
        handle: Handle,
        jpeg: *const u8,
        len: c_ulong,
        width: *mut c_int,
        height: *mut c_int,
        subsampling: *mut c_int,
        color: *mut c_int,
    ) -> c_int;
    fn tjDecompress2(
        handle: Handle,
        jpeg: *const u8,
        len: c_ulong,
        dst: *mut u8,
        width: c_int,
        pitch: c_int,
        height: c_int,
        format: c_int,
        flags: c_int,
    ) -> c_int;
}

struct Decoder(Handle);
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the handle is non-null, uniquely owned and destroyed once.
        unsafe {
            tjDestroy(self.0);
        }
    }
}

fn decode_jpeg(jpeg: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    const TJPF_RGB: c_int = 0;
    const TJSAMP_444: c_int = 0;
    const TJCS_YCBCR: c_int = 1;
    const STOP_ON_WARNING: c_int = 8192;
    let pixels = width.checked_mul(height).ok_or(DecodeError::Limit)?;
    if pixels == 0 || pixels > MAX_PIXELS || jpeg.is_empty() {
        return Err(Invalid("OPPO JPEG size"));
    }
    let len = c_ulong::try_from(jpeg.len()).map_err(|_| DecodeError::Limit)?;
    // SAFETY: creating a decompressor has no caller preconditions.
    let handle = unsafe { tjInitDecompress() };
    if handle.is_null() {
        return Err(DecodeError::Limit);
    }
    let decoder = Decoder(handle);
    let (mut w, mut h, mut sub, mut color) = (0, 0, 0, 0);
    // SAFETY: the JPEG slice stays live for the call. All four outputs
    // are writable, disjoint C integers.
    let rc = unsafe {
        tjDecompressHeader3(
            decoder.0,
            jpeg.as_ptr(),
            len,
            &mut w,
            &mut h,
            &mut sub,
            &mut color,
        )
    };
    if rc != 0
        || w != width as c_int
        || h != height as c_int
        || sub != TJSAMP_444
        || color != TJCS_YCBCR
    {
        return Err(Unsupported("OPPO gain JPEG layout"));
    }
    let pitch = w.checked_mul(3).ok_or(DecodeError::Limit)?;
    let size = (pitch as usize)
        .checked_mul(h as usize)
        .ok_or(DecodeError::Limit)?;
    let mut dst = heif_pixels::reserve_pixels(size)?;
    dst.resize(size, 0);
    // SAFETY: the same immutable JPEG has verified, positive w and h.
    // No scaling is requested. TJPF_RGB writes w*3 bytes per row, and
    // dst has exactly h rows of that pitch. Neither slice aliases the other.
    let rc = unsafe {
        tjDecompress2(
            decoder.0,
            jpeg.as_ptr(),
            len,
            dst.as_mut_ptr(),
            w,
            pitch,
            h,
            TJPF_RGB,
            STOP_ON_WARNING,
        )
    };
    if rc != 0 {
        return Err(Invalid("OPPO gain JPEG"));
    }
    Ok(dst)
}

fn input(data: &[u8], threads: u32) -> Result<OppoGainMap<'_>> {
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    OppoGainMap::parse(data)
        .map_err(Container)?
        .ok_or(Unsupported("missing OPPO local gain map"))
}
fn decode(map: &OppoGainMap<'_>) -> Result<RgbGainMap> {
    Ok(RgbGainMap {
        width: map.width,
        height: map.height,
        rgb: decode_jpeg(map.jpeg, map.width, map.height)?,
        headroom: map.metadata.alternate_hdr_headroom.exp2() as f32,
    })
}

/// Decode the indexed 4:4:4 JPEG local gain map of a supported OPPO HEIC.
pub fn decode_oppo_gain_map(data: &[u8]) -> Result<RgbGainMap> {
    decode_oppo_gain_map_with_threads(data, 1)
}

/// As [`decode_oppo_gain_map`]. A single JPEG uses one decoder regardless
/// of the 1–64 worker budget.
pub fn decode_oppo_gain_map_with_threads(data: &[u8], threads: u32) -> Result<RgbGainMap> {
    decode(&input(data, threads)?)
}

/// Reconstruct full-headroom linear RGB16 for the supported OPPO layout.
/// This is a vendor interpretation, independent of the HEIF ISO entry points.
pub fn decode_oppo_hdr(data: &[u8]) -> Result<HdrImage> {
    decode_oppo_hdr_with_threads(data, 1)
}

/// As [`decode_oppo_hdr`] with 1–64 workers for the HEVC primary grid.
pub fn decode_oppo_hdr_with_threads(data: &[u8], threads: u32) -> Result<HdrImage> {
    let record = input(data, threads)?;
    let mut grid = ImageIndex::parse(record.heif)
        .map_err(Container)?
        .grid()
        .map_err(Container)?;
    grid.icc_profile = Some(record.icc_profile);
    let map = decode(&record)?;
    rgb::compose(
        super::Base::new(grid, threads),
        map,
        &record.metadata,
        super::Display::native(record.metadata.alternate_hdr_headroom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_payloads_before_composition() {
        assert!(decode_jpeg(&[255, 216, 255, 217], 64, 64).is_err());
        assert!(decode_jpeg(&[0], u32::MAX, 2).is_err());
        assert!(decode_jpeg(&[], 0, 1).is_err());
        for n in [0, 65] {
            assert_eq!(
                decode_oppo_hdr_with_threads(&[], n).unwrap_err(),
                Invalid("thread count")
            );
        }
    }
}
