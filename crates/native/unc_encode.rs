// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{EncodeError, EncodeMode, PlanarImage, encode_planar};
use heif_core::uncompressed::{Image, kind};

/// Encode an uncompressed YCbCr or monochrome image via [encode_planar].
/// Components must have matching unsigned 8/10/12-bit precision. No rescaling,
/// chroma conversion or color profile conversion is applied.
pub fn encode_uncompressed_yuv(image: &Image, mode: EncodeMode) -> Result<Vec<u8>, EncodeError> {
    let components = &image.layout.components;
    if components
        .windows(2)
        .any(|pair| pair[0].depth != pair[1].depth)
    {
        return Err(EncodeError::Invalid("mixed component bit depths"));
    }
    if components.iter().any(|c| c.kind == kind::RED) {
        return Err(EncodeError::Invalid("expected monochrome or YCbCr"));
    }
    let planar = PlanarImage::try_from(image).map_err(|err| match err {
        heif_pixels::PixelError::Limit => EncodeError::Limit,
        _ => EncodeError::Invalid("uncompressed planar samples"),
    })?;
    encode_planar(&planar, mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heif_core::uncompressed::{Layout, Sampling};

    fn check_mixed(image: &Image) {
        assert_eq!(image.layout.sampling, Sampling::Yuv420);
        let parts = image
            .layout
            .components
            .iter()
            .map(|c| (c.kind, c.depth))
            .collect::<Vec<_>>();
        assert_eq!(parts, [(kind::Y, 10), (kind::CB, 8), (kind::CR, 8)]);
        assert_eq!(
            encode_uncompressed_yuv(image, EncodeMode::Lossless),
            Err(EncodeError::Invalid("mixed component bit depths"))
        );
    }

    #[test]
    fn matching_and_mixed_yuv_depths() {
        let uniform = Layout::yuv(8, Sampling::Yuv420).blank(64, 64).unwrap();
        let output = encode_uncompressed_yuv(&uniform, EncodeMode::Lossless).unwrap();
        assert_eq!(
            crate::decode_planar(&output).unwrap().bytes,
            vec![0; 64 * 64 * 3 / 2]
        );
        let mut layout = uniform.layout;
        layout.components[0].depth = 10;
        check_mixed(&layout.blank(64, 64).unwrap());
    }

    // libheif v1.23.7 tests/uncompressed_mixed_chroma_depth_encode.cc.
    #[test]
    #[ignore = "libheif 1.23.7 in-memory fixture"]
    fn upstream_unc_mixed_chroma_depth_encode() {
        let dir = std::path::PathBuf::from(std::env::var_os("UNC_FIXTURES").unwrap());
        let bytes = std::fs::read(dir.join("mixed_chroma_depth_encode/000.heif")).unwrap();
        let image = Image::decode(&bytes).unwrap();
        assert_eq!((image.width, image.height), (512, 512));
        check_mixed(&image);
    }
}
