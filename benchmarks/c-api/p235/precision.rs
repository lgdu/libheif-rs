// SPDX-License-Identifier: LGPL-3.0-or-later
use heif_pixels::{AlphaPrecision, PixelError, PlaneView, WideFormat};
use std::fs;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for codec in ["heic", "avif"] {
        for bits in [10, 12] {
            let data = fs::read(format!("mixed-{bits}.{codec}"))?;
            for (chroma, format) in [(13, WideFormat::RgbaBe), (15, WideFormat::RgbaLe)] {
                for precision in [AlphaPrecision::Preserve, AlphaPrecision::Libheif] {
                    let convert = |color: PlaneView<'_>,
                                   mask: PlaneView<'_>,
                                   prem: bool|
                     -> Result<_, PixelError> {
                        assert!(!prem);
                        let native = color.to_wide_rgba_with_precision(format, &mask, precision)?;
                        let result = color.to_wide_rgba_at_depth(format, &mask, precision, 12)?;
                        assert_eq!(result.bit_depth, 12);
                        Ok((native, result))
                    };
                    let (native, result) = if codec == "heic" {
                        heif_heic::with_decoded_alpha_planes(&data, convert)??
                    } else {
                        heif_avif::with_decoded_alpha_planes(&data, convert)??
                    };
                    let base = format!("{codec}-{bits}-{chroma}-{precision:?}");
                    fs::write(format!("{base}-{}.native", native.bit_depth), native.bytes)?;
                    fs::write(format!("{base}.wide"), result.bytes)?;
                }
            }
        }
    }
    Ok(())
}
