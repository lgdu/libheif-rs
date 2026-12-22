// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode the opaque 8-bit 4:2:0 primary picture of a static AVIF into RGB8.
//! Decode with dav1d. The optional `encode` feature adds single-image RGB8
//! encoding with libaom. Both APIs borrow the input and return owned output.

use heif_core::{FileType, ItemError, PrimaryItem};
use std::fmt;

#[cfg(feature = "encode")]
mod encoder;
mod native;
#[cfg(feature = "encode")]
pub use encoder::{EncodeError, encode, encode_with_threads};

pub use heif_pixels::{Image, MAX_PIXELS};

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
            Self::Unsupported(s) => write!(f, "unsupported AVIF {s}"),
            Self::Invalid(s) => write!(f, "invalid AVIF {s}"),
            Self::Limit => write!(f, "AVIF resource limit exceeded"),
            Self::Codec => write!(f, "dav1d failed to decode the primary image"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Decode with one dav1d thread and nearest-neighbour chroma upsampling.
pub fn decode(data: &[u8]) -> Result<Image, DecodeError> {
    decode_with_threads(data, 1)
}

/// Decode with an explicit dav1d thread budget (1 to 64).
pub fn decode_with_threads(data: &[u8], threads: u32) -> Result<Image, DecodeError> {
    Ok(run(data, threads, false, None)?.into_rgb())
}

fn run(
    data: &[u8],
    threads: u32,
    planar: bool,
    timing: Option<&mut native::Timing>,
) -> Result<native::Output, DecodeError> {
    use DecodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    let ty = FileType::parse(data).map_err(|_| Invalid("file type"))?;
    if &ty.major_brand == b"avis"
        || (&ty.major_brand != b"avif" && !ty.compatible_brands().any(|b| &b == b"avif"))
    {
        return Err(Unsupported("brand"));
    }
    let item = PrimaryItem::parse(data).map_err(Container)?;
    if &item.kind != b"av01" {
        return Err(Unsupported("primary item type"));
    }
    if item.has_transform || item.has_auxiliary {
        return Err(Unsupported("transform or auxiliary image"));
    }
    if item.width.checked_mul(item.height).ok_or(Limit)? > MAX_PIXELS {
        return Err(Limit);
    }
    if item.pixel_depths.is_some_and(|d| d != [8, 8, 8]) {
        return Err(Unsupported("pixel depth"));
    }
    let config = item.av1_config.ok_or(Invalid("missing av1C"))?;
    let (header, obus) = config
        .split_first_chunk::<4>()
        .ok_or(Invalid("short av1C"))?;
    if header[0] != 0x81 || header[1] >> 5 != 0 || (header[2] & 0x7c) != 0x0c {
        return Err(Unsupported("AV1 configuration"));
    }
    // An optional av1C prefix is part of the coded input. Keep the common
    // case borrowed and include any necessary join in the measured heap.
    let mut joined = Vec::new();
    let packet = if obus.is_empty() {
        item.data.as_ref()
    } else {
        let size = obus.len().checked_add(item.data.len()).ok_or(Limit)?;
        if size > 256 << 20 {
            return Err(Limit);
        }
        joined.try_reserve_exact(size).map_err(|_| Limit)?;
        joined.extend_from_slice(obus);
        joined.extend_from_slice(&item.data);
        &joined
    };
    native::decode(packet, &item, threads, planar, timing)
}

/// Instrumentation used only by the isolated benchmark worker.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    use super::DecodeError;
    #[cfg(feature = "encode")]
    pub use super::encoder::{run as encode, version as aom_version, version as encoder_version};
    pub use super::native::{Output, Timing, version};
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
