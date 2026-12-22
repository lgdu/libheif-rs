// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode a single opaque 8-, 10- or 12-bit HEIC picture from an in-memory file.
//! Supported source layouts are monochrome, 4:2:0, 4:2:2 and 4:4:4.
//! Rust reads the container, validates HEVC framing and returns RGB8, wide RGB(A) or
//! native-depth YUV from borrowed libde265 planes. The optional `encode`
//! feature adds lossy and lossless encoding for full-range inputs in those
//! layouts and bit depths, plus RGB8. The installed x265 must support the
//! requested bit depth. No libheif linkage is required.

use heif_core::{FileType, ItemError, PrimaryItem};
use std::fmt;

mod aperture;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
pub use encoder::{
    EncodeError, encode, encode_lossless, encode_lossless_with_threads, encode_planar,
    encode_planar_in_place, encode_planar_in_place_with_threads, encode_planar_with_threads,
    encode_with_threads, planar_input_capacity,
};
#[cfg(feature = "encode")]
pub use heif_pixels::EncodeMode;
mod hevc;
mod native;

pub use heif_pixels::{
    ChromaFilter, Format, Image, MAX_PIXELS, PixelError, PlanarImage, PlanarInfo, PlaneView,
    WideFormat, WideImage,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Container(ItemError),
    Unsupported(&'static str),
    Invalid(&'static str),
    /// The output slice cannot hold all visible planes. No bytes were written.
    OutputTooSmall {
        required: usize,
    },
    Limit,
    Codec,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(e) => e.fmt(f),
            Self::Unsupported(s) => write!(f, "unsupported HEIC {s}"),
            Self::Invalid(s) => write!(f, "invalid HEIC {s}"),
            Self::OutputTooSmall { required } => {
                write!(f, "HEIC planar output requires {required} bytes")
            }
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

/// Decode an opaque primary picture to packed 16-bit RGB or RGBA words.
/// 10/12-bit inputs retain their precision. 8-bit samples expand to 10 bits.
/// Use [`with_decoded_planes`] and [`PlaneView::write_wide_rgb`] to reuse storage.
pub fn decode_wide(data: &[u8], format: WideFormat) -> Result<WideImage, DecodeError> {
    decode_wide_with_threads(data, format, 1)
}

/// Like [`decode_wide`], with an explicit decoder thread budget (1 to 64).
pub fn decode_wide_with_threads(
    data: &[u8],
    format: WideFormat,
    threads: u32,
) -> Result<WideImage, DecodeError> {
    with_decoded_planes_with_threads(data, threads, |view| view.to_wide_rgb(format))?
        .map_err(DecodeError::from)
}

/// Decode the visible planes with one libde265 worker thread, preserving
/// the source bit depth and chroma sampling. Monochrome returns only Y.
/// Each 10- or 12-bit sample occupies the low bits of a little-endian u16.
pub fn decode_planar(data: &[u8]) -> Result<PlanarImage, DecodeError> {
    decode_planar_with_threads(data, 1)
}

/// Like [`decode_planar`], with an explicit decoder thread budget (1 to 64).
pub fn decode_planar_with_threads(data: &[u8], threads: u32) -> Result<PlanarImage, DecodeError> {
    Ok(run(data, threads, true, None)?.into_planar())
}

/// Decode into a reusable slice with one libde265 worker thread. The output
/// matches [`decode_planar`] byte for byte, including little-endian 10- and
/// 12-bit samples. Visible rows are copied directly from the decoder picture.
///
/// Only the first [`PlanarInfo::byte_len`] bytes are written. Use
/// [`PlanarInfo::required_bytes`] for known visible dimensions and format.
/// A short slice is left untouched and [`DecodeError::OutputTooSmall`]
/// reports the required size.
pub fn decode_planar_into(data: &[u8], output: &mut [u8]) -> Result<PlanarInfo, DecodeError> {
    decode_planar_into_with_threads(data, output, 1)
}

/// Like [`decode_planar_into`], with an explicit decoder thread budget (1 to 64).
pub fn decode_planar_into_with_threads(
    data: &[u8],
    output: &mut [u8],
    threads: u32,
) -> Result<PlanarInfo, DecodeError> {
    run_into(data, output, threads, None)
}

fn run_into(
    data: &[u8],
    output: &mut [u8],
    threads: u32,
    timing: Option<&mut native::Timing>,
) -> Result<PlanarInfo, DecodeError> {
    with_picture(data, threads, timing, |picture| {
        picture.view().copy_into(output)
    })?
    .map_err(DecodeError::from)
}

/// Borrow the visible libde265 rows during a single callback, without
/// copying the frame. Uses one worker thread. Each 10- or 12-bit sample
/// occupies the low bits of a native-endian u16. Use [`decode_planar`] for
/// owned planes.
///
/// The decoder releases the picture when the callback returns or unwinds.
/// Row slices cannot escape the callback.
///
/// ```compile_fail
/// fn first_row(data: &[u8]) -> &[u8] {
///     heif_heic::with_decoded_planes(data, |view| view.row(0, 0).unwrap()).unwrap()
/// }
/// ```
pub fn with_decoded_planes<T>(
    data: &[u8],
    f: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T, DecodeError> {
    with_decoded_planes_with_threads(data, 1, f)
}

/// Like [`with_decoded_planes`], with a decoder thread budget (1 to 64).
/// The callback remains synchronous and runs on the calling thread.
pub fn with_decoded_planes_with_threads<T>(
    data: &[u8],
    threads: u32,
    f: impl FnOnce(PlaneView<'_>) -> T,
) -> Result<T, DecodeError> {
    with_picture(data, threads, None, |picture| f(picture.view()))
}

fn run(
    data: &[u8],
    threads: u32,
    planar: bool,
    timing: Option<&mut native::Timing>,
) -> Result<heif_pixels::Output, DecodeError> {
    with_picture(data, threads, timing, |picture| picture.render(planar))?
}

fn with_picture<T>(
    data: &[u8],
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Borrowed<'_, '_>) -> T,
) -> Result<T, DecodeError> {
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
    let mut decoder = native::Decoder::new(threads, timing)?;
    // Validate every SPS, including in-band updates, before decoding can
    // allocate a picture. push_NAL only queues data in libde265.
    let format = hevc::submit(&item, |nal| decoder.push(nal))?;
    let display = aperture::Area::from_item(&item, format)?;
    decoder.finish(&item, display, format, consume)
}

/// Private interface for the isolated measurement process.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    #[cfg(feature = "encode")]
    pub use super::encoder::{
        planar_input_capacity, run as encode, run_lossless as encode_lossless,
        run_planar as encode_planar, run_planar_in_place as encode_planar_in_place,
        version as encoder_version,
    };
    pub use super::native::{Timing, version};
    use super::{DecodeError, PlanarInfo, PlaneView};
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
    pub fn decode_planar_into(
        data: &[u8],
        output: &mut [u8],
        threads: u32,
        timing: Option<&mut Timing>,
    ) -> Result<PlanarInfo, DecodeError> {
        super::run_into(data, output, threads, timing)
    }

    pub fn with_decoded_planes<T>(
        data: &[u8],
        threads: u32,
        timer: Option<&mut Timing>,
        f: impl FnOnce(PlaneView<'_>) -> T,
    ) -> Result<T, DecodeError> {
        super::with_picture(data, threads, timer, |picture| f(picture.view()))
    }
}
