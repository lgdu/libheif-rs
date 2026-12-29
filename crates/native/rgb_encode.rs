// SPDX-License-Identifier: LGPL-3.0-or-later
//! Shared RGB8 downsampling selection for still AVIF and HEIC.
use super::{
    ENCODE_COLOR, EncodeError, EncodeMode, Format, PlanarImage, encode, encode_planar,
    storage_dimensions,
};
use crate::{ChromaDownsampling, SequenceColorOptions};
use heif_pixels::{ColorConversionError, ColorLayout, ColorState, PixelError};

/// Encode packed RGB8 to 4:2:0 with an explicit chroma filter and one codec
/// thread. Quality is in 0..=100. Average preserves the output of [encode].
/// SharpYuv uses sharpyuv-rs by default. A disabled filter returns an error
/// instead of silently selecting a different algorithm.
pub fn encode_with_downsampling(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    downsampling: ChromaDownsampling,
) -> Result<Vec<u8>, EncodeError> {
    if downsampling == ChromaDownsampling::Average {
        return encode(rgb, width, height, quality);
    }
    if quality > 100 {
        return Err(EncodeError::Invalid("quality"));
    }
    storage_dimensions(width, height)?;
    let source = ColorState {
        layout: ColorLayout::RgbLe,
        bit_depth: 8,
        alpha: false,
        matrix: 0,
        full_range: true,
    };
    let target = ColorState {
        layout: ColorLayout::Ycbcr420,
        matrix: ENCODE_COLOR.matrix,
        ..source
    };
    let bytes = source
        .convert(
            width,
            height,
            rgb,
            target,
            SequenceColorOptions {
                downsampling,
                only_use_preferred_chroma_algorithm: true,
                ..Default::default()
            },
        )
        .map_err(|e| match e {
            ColorConversionError::Pixels(PixelError::Limit) => EncodeError::Limit,
            ColorConversionError::Downsampling => {
                EncodeError::Invalid("unavailable chroma downsampling")
            }
            _ => EncodeError::Invalid("RGB data"),
        })?;
    encode_planar(
        &PlanarImage {
            width,
            height,
            format: Format::I420,
            source_color: ENCODE_COLOR,
            bytes,
        },
        EncodeMode::Lossy(quality),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_filters_preserve_defaults_and_odd_edges() {
        use ChromaDownsampling::*;
        for (width, height) in [(65, 67), (64, 64)] {
            let rgb: Vec<_> = (0..width * height * 3)
                .map(|i| (i * 27 + i / 7) as u8)
                .collect();
            let write = |down| encode_with_downsampling(&rgb, width, height, 82, down);
            let average = write(Average).unwrap();
            assert_eq!(average, encode(&rgb, width, height, 82).unwrap());
            let nearest = write(Nearest).unwrap();
            assert_ne!(nearest, average);
            if !heif_pixels::SHARP_YUV_AVAILABLE {
                assert_eq!(
                    write(SharpYuv),
                    Err(EncodeError::Invalid("unavailable chroma downsampling"))
                );
                continue;
            }
            let sharp = write(SharpYuv).unwrap();
            assert_ne!(sharp, average);
            assert_ne!(sharp, nearest);
            let decoded = crate::decode(&sharp).unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert!(encode_with_downsampling(&rgb[1..], width, height, 82, SharpYuv).is_err());
            assert!(encode_with_downsampling(&rgb, width, height, 101, SharpYuv).is_err());
        }
    }
}
