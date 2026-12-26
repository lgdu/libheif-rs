// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{DecodeError, PlanarImage, Result};
use heif_core::uncompressed::Image;

/// Preserve the generic player's planar contract. The typed UncompressedTrack
/// API exposes arbitrary native components without silently dropping channels.
pub(super) fn planar(image: Image) -> Result<PlanarImage> {
    PlanarImage::try_from(&image).map_err(|err| match err {
        heif_pixels::PixelError::Limit => DecodeError::Container(heif_core::ItemError::Limit),
        _ => DecodeError::Invalid("use UncompressedTrack for custom components"),
    })
}
