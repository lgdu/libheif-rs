// SPDX-License-Identifier: LGPL-3.0-or-later
//! A single opaque 8- or 10-bit 4:2:0 HEIC picture, decoded from an in-memory file.
//! Rust reads the container, validates HEVC framing and returns RGB8 or
//! native-depth YUV from borrowed libde265 planes. The optional `encode`
//! feature adds lossy RGB8 encoding with x265. No libheif linkage is required.

use heif_core::{FileType, ItemError, PrimaryItem};
use std::fmt;

mod aperture;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
pub use encoder::{EncodeError, encode, encode_with_threads};
mod hevc;
mod native;

pub use heif_pixels::{Format, Image, MAX_PIXELS, PlanarImage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Container(ItemError),
    Unsupported(&'static str),
    Invalid(&'static str),
    Limit,
    Codec,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(e) => e.fmt(f),
            Self::Unsupported(s) => write!(f, "unsupported HEIC {s}"),
            Self::Invalid(s) => write!(f, "invalid HEIC {s}"),
            Self::Limit => write!(f, "HEIC resource limit exceeded"),
            Self::Codec => write!(f, "libde265 failed to decode the primary image"),
        }
    }
}
impl std::error::Error for DecodeError {}

/// Decode with one libde265 worker thread and nearest-neighbour chroma upsampling.
/// RGB8 conversion does not apply HDR tone mapping.
pub fn decode(data: &[u8]) -> Result<Image, DecodeError> {
    decode_with_threads(data, 1)
}

/// Decode with an explicit libde265 worker thread count (1 to 64).
pub fn decode_with_threads(data: &[u8], threads: u32) -> Result<Image, DecodeError> {
    Ok(run(data, threads, false, None)?.into_rgb())
}

/// Decode the visible 4:2:0 planes with one libde265 worker thread,
/// preserving the source bit depth without color conversion.
pub fn decode_planar(data: &[u8]) -> Result<PlanarImage, DecodeError> {
    Ok(run(data, 1, true, None)?.into_planar())
}

fn run(
    data: &[u8],
    threads: u32,
    planar: bool,
    timing: Option<&mut native::Timing>,
) -> Result<heif_pixels::Output, DecodeError> {
    use DecodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    let file = FileType::parse(data).map_err(|_| Invalid("file type"))?;
    if !std::iter::once(file.major_brand)
        .chain(file.compatible_brands())
        .any(|b| matches!(&b, b"heic" | b"heix" | b"mif1"))
    {
        return Err(Unsupported("brand"));
    }
    let item = PrimaryItem::parse(data).map_err(Container)?;
    if &item.kind != b"hvc1" {
        return Err(Unsupported("primary item type"));
    }
    if item.has_orientation || item.has_auxiliary {
        return Err(Unsupported("orientation or auxiliary image"));
    }
    if item.width.checked_mul(item.height).ok_or(Limit)? > MAX_PIXELS {
        return Err(Limit);
    }
    let display = aperture::Area::from_item(&item)?;
    let mut decoder = native::Decoder::new(threads, timing)?;
    // Validate every SPS, including in-band updates, before decoding can
    // allocate a picture. push_NAL only queues data in libde265.
    let format = hevc::submit(&item, |nal| decoder.push(nal))?;
    decoder.finish(&item, display, planar, format)
}

/// Private interface for the isolated measurement process.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    use super::DecodeError;
    #[cfg(feature = "encode")]
    pub use super::encoder::{run as encode, version as encoder_version};
    pub use super::native::{Timing, version};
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
}
