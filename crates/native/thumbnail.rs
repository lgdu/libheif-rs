// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{EncodeError, EncodeMode, Image, PixelError, encode, encode_lossless};
use heif_core::{ItemError, mux_thumbnail};

/// Encode packed RGB8 together with one thumbnail, using the same mode
/// and a one-thread budget for both pictures. The thumbnail uses the
/// original RGB samples before compression. As in [`encode`], the source
/// YCbCr description is informational and is not embedded.
///
/// [`Image::thumbnail`] rounds both scaled dimensions down to even values.
/// Images already within the bound produce a single-item file.
pub fn encode_with_thumbnail(
    image: &Image,
    mode: EncodeMode,
    max_edge: u32,
) -> Result<Vec<u8>, EncodeError> {
    let encode_one = |im: &Image| match mode {
        EncodeMode::Lossy(q) => encode(&im.rgb, im.width, im.height, q),
        EncodeMode::Lossless => encode_lossless(&im.rgb, im.width, im.height),
    };
    if matches!(mode, EncodeMode::Lossy(101..)) {
        return Err(EncodeError::Invalid("quality"));
    }
    if image.width > 65535 || image.height > 65535 {
        return Err(EncodeError::Limit);
    }
    let thumb = image.thumbnail(max_edge).map_err(|err| match err {
        PixelError::Limit => EncodeError::Limit,
        _ => EncodeError::Invalid("thumbnail dimensions or RGB8 layout"),
    })?;
    let Some(thumb) = thumb else {
        return encode_one(image);
    };
    let small = encode_one(&thumb)?;
    drop(thumb);
    let main = encode_one(image)?;
    mux_thumbnail(&main, &small).map_err(|err| match err {
        ItemError::Limit => EncodeError::Limit,
        _ => EncodeError::Packet,
    })
}
