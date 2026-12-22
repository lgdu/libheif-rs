// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode an opaque static AVIF primary picture into RGB8 or planar YUV
//! with dav1d. Supported source formats are 8- and 10-bit 4:2:0 and 8-bit
//! 4:4:4. The optional `encode` feature adds single-image RGB8 encoding with
//! libaom. The APIs borrow the input and return owned output.

use heif_core::{FileType, ItemError, Nclx, PrimaryItem};
use std::fmt;

#[cfg(feature = "encode")]
mod encoder;
mod native;
#[cfg(feature = "encode")]
pub use encoder::{EncodeError, encode, encode_with_threads};

pub use heif_pixels::{Format, Image, MAX_PIXELS};

/// Visible Y, U and V planes in order, tightly packed in top-down rows.
/// In 4:2:0 each chroma dimension is half the luma dimension, rounded up.
/// 10-bit samples occupy the low bits of little-endian u16 words.
#[derive(Debug)]
pub struct PlanarImage {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub format: Format,
    pub bytes: Vec<u8>,
}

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
/// RGB8 conversion does not apply HDR tone mapping.
pub fn decode(data: &[u8]) -> Result<Image, DecodeError> {
    decode_with_threads(data, 1)
}

/// Decode with an explicit dav1d thread budget (1 to 64).
pub fn decode_with_threads(data: &[u8], threads: u32) -> Result<Image, DecodeError> {
    Ok(run(data, threads, false, None)?.into_rgb())
}

/// Decode with one dav1d thread, preserving the source depth and chroma
/// sampling without color conversion or HDR tone mapping.
pub fn decode_planar(data: &[u8]) -> Result<PlanarImage, DecodeError> {
    let output = run(data, 1, true, None)?;
    Ok(PlanarImage {
        width: output.width,
        height: output.height,
        source_color: output.color,
        format: output.format,
        bytes: output.bytes,
    })
}

struct Av1Config {
    format: Format,
    chroma_position: u8,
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
    let config = item.av1_config.ok_or(Invalid("missing av1C"))?;
    let (header, obus) = config
        .split_first_chunk::<4>()
        .ok_or(Invalid("short av1C"))?;
    // av1C carries the profile followed by high_bitdepth, twelve_bit,
    // monochrome and horizontal/vertical chroma subsampling flags.
    if header[0] != 0x81 {
        return Err(Unsupported("AV1 configuration"));
    }
    let format = match (header[1] >> 5, header[2] & 0x7c) {
        (0, 0x0c) => Format::I420,
        (0, 0x4c) => Format::I420p10,
        (1, 0) => Format::I444,
        _ => return Err(Unsupported("AV1 configuration")),
    };
    if item
        .pixel_depths
        .is_some_and(|d| d != [format.bit_depth(); 3])
    {
        return Err(Unsupported("pixel depth"));
    }
    let chroma_position = header[2] & 3;
    if chroma_position == 3 {
        return Err(Invalid("reserved chroma position"));
    }
    let expected = Av1Config {
        format,
        chroma_position,
    };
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
    native::decode(packet, &item, expected, threads, planar, timing)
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
