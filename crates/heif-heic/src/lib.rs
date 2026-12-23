// SPDX-License-Identifier: LGPL-3.0-or-later
//! Decode a static 8-, 10- or 12-bit HEIC picture from an in-memory file.
//! Supported source layouts are monochrome, 4:2:0, 4:2:2 and 4:4:4.
//! Rust reads the container, validates HEVC framing and returns RGB8, wide RGB(A) or
//! native-depth YUV from borrowed libde265 planes. The optional `encode`
//! feature adds lossy and lossless encoding for full-range inputs in those
//! layouts and bit depths, plus RGB8. The installed x265 must support the
//! requested bit depth. No libheif linkage is required.
//!
//! RGB and plain planar entry points reject stored alpha. Depth and other
//! auxiliary images alone do not affect coverage. Use [`decode_depth`] for
//! native depth samples and [`decode_rgba`] for optional 8-bit alpha.
//! Use [`decode_planar_with_alpha`] for native alpha and [`decode_wide_rgba`]
//! for 16-bit RGBA words. The `encode` feature adds `encode_rgba`,
//! `encode_rgba_with_options` and `encode_planar_with_alpha`.

use heif_core::{FileType, ItemError, PrimaryItem};
use std::fmt;

mod aperture;
#[cfg(feature = "encode")]
#[path = "../../native/encode_rgba.rs"]
mod encode_rgba;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
pub use encode_rgba::{
    encode_planar_with_alpha, encode_rgba, encode_rgba_with_options, encode_rgba_with_threads,
};
#[cfg(feature = "encode")]
#[path = "../../native/thumbnail.rs"]
mod thumbnail;
#[cfg(feature = "encode")]
pub use encoder::{
    EncodeError, encode, encode_lossless, encode_lossless_with_threads, encode_planar,
    encode_planar_in_place, encode_planar_in_place_with_threads, encode_planar_with_threads,
    encode_with_threads, planar_input_capacity,
};
#[cfg(feature = "encode")]
pub use heif_pixels::{AlphaOptions, EncodeMode};
#[cfg(feature = "encode")]
pub use thumbnail::encode_with_thumbnail;
mod hevc;
mod native;
#[path = "../../native/rgba.rs"]
mod rgba;
pub use heif_pixels::{AlphaImage, RgbaImage};
pub use rgba::{
    decode_depth, decode_item_planar_with_alpha, decode_item_rgba, decode_item_wide_rgba,
    decode_planar_with_alpha, decode_planar_with_alpha_and_threads, decode_planar_with_alpha_into,
    decode_planar_with_alpha_into_and_threads, decode_rgba, decode_rgba_with_threads,
    decode_wide_rgba, decode_wide_rgba_with_threads, with_decoded_alpha_planes,
    with_decoded_alpha_planes_with_threads,
};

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

/// Decode a selected opaque, independently coded image or thumbnail to
/// RGB8, using one worker. Get its ID from [`heif_core::ImageIndex`].
/// Unknown IDs never fall back to the primary image.
pub fn decode_item(data: &[u8], id: u32) -> Result<Image, DecodeError> {
    Ok(with_selected(data, Some(id), 1, None, |picture| picture.render(false))??.into_rgb())
}

/// Decode a selected image by ID, retaining native precision and sampling.
pub fn decode_item_planar(data: &[u8], id: u32) -> Result<PlanarImage, DecodeError> {
    Ok(with_selected(data, Some(id), 1, None, |picture| picture.render(true))??.into_planar())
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
    with_selected(data, None, threads, timing, consume)
}

fn with_selected<T>(
    data: &[u8],
    id: Option<u32>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Borrowed<'_, '_>) -> T,
) -> Result<T, DecodeError> {
    use DecodeError::*;
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    let item = rgba::opaque_item(data, id)?;
    with_coded(item, threads, timing, consume)
}

fn check_brand(data: &[u8]) -> Result<(), DecodeError> {
    use DecodeError::*;
    let file = FileType::parse(data).map_err(|_| Invalid("file type"))?;
    if !std::iter::once(file.major_brand)
        .chain(file.compatible_brands())
        .any(|b| matches!(&b, b"heic" | b"heix" | b"mif1"))
    {
        return Err(Unsupported("brand"));
    }
    Ok(())
}

fn with_coded<T>(
    item: PrimaryItem<'_>,
    threads: u32,
    timing: Option<&mut native::Timing>,
    consume: impl FnOnce(&native::Borrowed<'_, '_>) -> T,
) -> Result<T, DecodeError> {
    let (decoder, display, format) = prepare_coded(&item, threads, timing)?;
    decoder.finish(&item, display, format, consume)
}

fn prepare_coded<'a>(
    item: &PrimaryItem<'_>,
    threads: u32,
    timing: Option<&'a mut native::Timing>,
) -> Result<(native::Decoder<'a>, aperture::Area, Format), DecodeError> {
    use DecodeError::*;
    if &item.kind != b"hvc1" {
        return Err(Unsupported("primary item type"));
    }
    if item.has_orientation {
        return Err(Unsupported("orientation"));
    }
    if item.width.checked_mul(item.height).ok_or(Limit)? > MAX_PIXELS {
        return Err(Limit);
    }
    let mut decoder = native::Decoder::new(threads, timing)?;
    // Validate every SPS, including in-band updates, before decoding can
    // allocate a picture. push_NAL only queues data in libde265.
    let format = hevc::submit(item, |nal| decoder.push(nal))?;
    let display = aperture::Area::from_item(item, format)?;
    Ok((decoder, display, format))
}

fn owned_frames(
    color: PrimaryItem<'_>,
    alpha: PrimaryItem<'_>,
    threads: u32,
    mut timing: Option<&mut native::Timing>,
) -> Result<(PlanarImage, PlanarImage), DecodeError> {
    let color = native::owned::decode(color, threads, timing.as_deref_mut())?;
    let alpha = native::owned::decode(alpha, threads, timing)?;
    Ok((color, alpha))
}

/// Private interface for the isolated measurement process.
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench {
    #[cfg(feature = "encode")]
    pub use super::encode_rgba::{run as encode_rgba, run_planar as encode_planar_with_alpha};
    #[cfg(feature = "encode")]
    pub use super::encoder::{
        planar_input_capacity, run as encode, run_lossless as encode_lossless,
        run_planar as encode_planar, run_planar_in_place as encode_planar_in_place,
        version as encoder_version,
    };
    pub use super::native::{Timing, version};
    pub use super::rgba::{
        run as decode_rgba, run_borrowed as with_decoded_alpha_planes,
        run_planar as decode_planar_with_alpha, run_planar_into as decode_planar_with_alpha_into,
    };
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
