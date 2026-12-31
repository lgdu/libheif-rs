// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{ChromaFilter, Format, PixelError, PlanarImage, PlanarInfo, get, put, reserve_pixels};
use heif_core::ChromaLocation;

impl PlanarImage {
    /// Expand a stored 4:2:0 image to 4:4:4 with bilinear interpolation
    /// at the given H.273 location. Call before cropping or rotating.
    /// The two interpolation passes share a single round-to-nearest step.
    pub fn upsample_420(&self, location: ChromaLocation) -> Result<Self, PixelError> {
        let format = match self.format {
            Format::I420 => Format::I444,
            Format::I420p10 => Format::I444p10,
            Format::I420p12 => Format::I444p12,
            _ => return Err(PixelError::Layout),
        };
        if location == ChromaLocation::Center {
            return self.resample_chroma(format, ChromaFilter::Bilinear);
        }
        if self.source_color.matrix == 0 {
            return Err(PixelError::UnsupportedMatrix);
        }
        self.validate()?;
        let size =
            PlanarInfo::required_bytes(self.width, self.height, format).ok_or(PixelError::Limit)?;
        let mut bytes = reserve_pixels(size)?;
        let w = self.width as usize;
        let h = self.height as usize;
        let step = self.format.bytes_per_sample();
        let (luma, colors) = self.bytes.split_at(w * h * step);
        bytes.extend_from_slice(luma);
        for plane in colors.chunks_exact(colors.len() / 2) {
            if step == 1 {
                expand::<1>(&mut bytes, plane, w, h, location);
            } else {
                expand::<2>(&mut bytes, plane, w, h, location);
            }
        }
        Ok(Self {
            width: self.width,
            height: self.height,
            format,
            source_color: self.source_color,
            bytes,
        })
    }
}

// The coordinate in quarter chroma samples is 2*luma - half_offset.
// Clamping before splitting the fraction also handles a one-pixel axis.
fn axis(luma: usize, half_offset: u8, length: usize) -> (usize, usize, u32) {
    let q = (luma * 2)
        .saturating_sub(half_offset.into())
        .min(4 * (length - 1));
    (q / 4, (q / 4 + 1).min(length - 1), (q % 4) as u32)
}
fn expand<const B: usize>(
    out: &mut Vec<u8>,
    src: &[u8],
    w: usize,
    h: usize,
    location: ChromaLocation,
) {
    let (xo, yo) = location.half_offsets();
    let cols = w.div_ceil(2);
    let rows = h.div_ceil(2);
    for y in 0..h {
        let (a, b, t) = axis(y, yo, rows);
        let top = &src[a * cols * B..];
        let bot = &src[b * cols * B..];
        let vertical = |x| get::<B>(top, x) * (4 - t) + get::<B>(bot, x) * t;
        for x in 0..w {
            let (left, right, s) = axis(x, xo, cols);
            put::<B>(
                out,
                ((4 - s) * vertical(left) + s * vertical(right) + 8) / 16,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ENCODE_COLOR;
    #[test]
    fn odd_extent_pulse_and_clamped_edges() {
        let image = PlanarImage {
            width: 3,
            height: 3,
            format: Format::I420,
            source_color: ENCODE_COLOR,
            bytes: [&[1; 9][..], &[0, 32, 64, 96], &[96, 64, 32, 0]].concat(),
        };
        for (code, expected) in [
            (0, [0, 16, 32, 16, 32, 48, 48, 64, 80]),
            (1, [0, 8, 24, 16, 24, 40, 48, 56, 72]),
            (2, [0, 16, 32, 32, 48, 64, 64, 80, 96]),
            (3, [0, 8, 24, 32, 40, 56, 64, 72, 88]),
            (4, [0, 16, 32, 0, 16, 32, 32, 48, 64]),
            (5, [0, 8, 24, 0, 8, 24, 32, 40, 56]),
        ] {
            let position = ChromaLocation::from_h273(code).unwrap();
            let result = image.upsample_420(position).unwrap();
            assert_eq!(result.bytes[..9], [1; 9]);
            assert_eq!(result.bytes[9..18], expected);
            assert_eq!(result.bytes[18..], expected.map(|x| 96 - x));
            assert!(result.upsample_420(position).is_err());
        }
    }
}
