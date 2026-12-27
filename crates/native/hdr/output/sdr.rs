// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit display mapping of a rendered HDR image. Raw bit-depth
//! conversion in the libheif C API remains independent.
use super::{DecodeError, HdrImage, HdrPrimaries, Matrix, Result};

/// How to map linear HDR light to an SDR display with white at 1.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdrToneMap {
    /// Keep reference white, clipping components outside the SDR gamut.
    Clip,
    /// Extended Reinhard on linear sRGB luminance. Map the image's declared
    /// headroom to white and use a common gain for the three components.
    Reinhard,
}

fn srgb(v: f64) -> u8 {
    let u = v.clamp(0., 1.);
    let signal = if u <= 0.0031308 {
        12.92 * u
    } else {
        1.055 * u.powf(1. / 2.4) - 0.055
    };
    (255. * signal).round() as u8
}

impl HdrImage {
    /// Convert rendered RGB16 to full-range RGB8 for an sRGB display.
    /// Supply the primaries of this linear image, including any conversion
    /// already requested during gain-map composition. No ICC is attached.
    pub fn to_srgb8(
        &self,
        source: HdrPrimaries,
        mapping: SdrToneMap,
    ) -> Result<heif_pixels::Image> {
        self.validate()?;
        let matrix = Matrix::between(source, HdrPrimaries::Srgb);
        let white = f64::from(self.headroom);
        let mut rgb = Vec::new();
        rgb.try_reserve_exact(self.rgb16_le.len() / 2)
            .map_err(|_| DecodeError::Limit)?;
        for pixel in self.rgb16_le.chunks_exact(6) {
            let channels = [0, 2, 4]
                .map(|i| f64::from(u16::from_le_bytes([pixel[i], pixel[i + 1]])) * white / 65535.);
            let [r, g, b] = channels;
            let linear = matrix
                .as_ref()
                .map_or(channels, |m| m.1.map(|[x, y, z]| x * r + y * g + z * b));
            let scale = match mapping {
                SdrToneMap::Clip => 1.,
                SdrToneMap::Reinhard => {
                    let y = (0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]).max(0.);
                    (1. + y / (white * white)) / (1. + y)
                }
            };
            rgb.extend(linear.map(|v| srgb(v * scale)));
        }
        Ok(heif_pixels::Image {
            width: self.width,
            height: self.height,
            rgb,
            source_color: heif_core::Nclx {
                primaries: 1,
                transfer: 13,
                matrix: 0,
                full_range: true,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_point_curve_and_gamut() {
        let mut frame = HdrImage {
            width: 5,
            height: 1,
            headroom: 4.,
            rgb16_le: [0u16, 4096, 16384, 32768, 65535]
                .into_iter()
                .flat_map(|v| v.to_le_bytes().repeat(3))
                .collect(),
        };
        for space in [
            HdrPrimaries::Srgb,
            HdrPrimaries::DisplayP3,
            HdrPrimaries::Bt2020,
        ] {
            for (mode, values) in [
                (SdrToneMap::Clip, [0, 137, 255, 255, 255]),
                (SdrToneMap::Reinhard, [0, 124, 193, 225, 255]),
            ] {
                let output = frame.to_srgb8(space, mode).unwrap();
                assert_eq!(
                    output.rgb,
                    values.into_iter().flat_map(|v| [v; 3]).collect::<Vec<_>>()
                );
                assert_eq!(output.source_color.matrix, 0);
            }
        }
        frame.headroom = 1.;
        frame.rgb16_le[0..2].copy_from_slice(&16384u16.to_le_bytes());
        let rgb = |space, mode| frame.to_srgb8(space, mode).unwrap().rgb;
        assert_eq!(
            rgb(HdrPrimaries::Srgb, SdrToneMap::Clip),
            rgb(HdrPrimaries::Srgb, SdrToneMap::Reinhard)
        );
        assert_eq!(
            rgb(HdrPrimaries::Bt2020, SdrToneMap::Clip)[..3],
            [172, 0, 0]
        );
        frame.headroom = f32::NAN;
        assert!(
            frame
                .to_srgb8(HdrPrimaries::Srgb, SdrToneMap::Clip)
                .is_err()
        );
    }
}
