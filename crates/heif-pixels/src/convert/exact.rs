// SPDX-License-Identifier: LGPL-3.0-or-later
//! Single-quantization RGB to non-constant-luminance YCbCr.
use super::{ChromaDownsampling, ColorConversionError, ColorLayout, ColorState, PixelError};
use crate::reserve_pixels;

impl ColorState {
    /// Convert full-range RGB to planar YCbCr using exact rational weights.
    ///
    /// Supports matrices 1, 4, 5, 6, 7 and 9 (2 defaults to 6), full or
    /// studio range and independent 8/10/12-bit source and destination.
    /// For Average, accumulate the chroma differences before quantization.
    /// At a partial edge only visible pixels contribute. Nearest samples
    /// the top left. SharpYUV is a separate reconstruction algorithm and
    /// is rejected when subsampling is required.
    ///
    /// Quantize each output once, rounding half codes up. Alpha is scaled
    /// over the full code range and is never included in the matrix. This
    /// opt-in path does not change [Self::convert] or [Self::convert_libheif].
    pub fn rgb_to_ycbcr_exact(
        self,
        width: u32,
        height: u32,
        input: &[u8],
        target: Self,
        downsampling: ChromaDownsampling,
    ) -> Result<Vec<u8>, ColorConversionError> {
        if !self.rgb()
            || !matches!(
                target.layout,
                ColorLayout::Ycbcr444 | ColorLayout::Ycbcr422 | ColorLayout::Ycbcr420
            )
            || input.len() != self.byte_len(width, height)?
        {
            return Err(PixelError::Layout.into());
        }
        let len = target.byte_len(width, height)?;
        let format = target.format()?;
        let dx = format.chroma_divisor();
        let dy = format.chroma_divisor_y();
        if dx != 1 && downsampling == ChromaDownsampling::SharpYuv {
            return Err(ColorConversionError::Downsampling);
        }
        const D: i64 = 10_000;
        let (kr, kb) = match target.signal()?.matrix {
            1 => (2126, 722),
            4 => (3000, 1100),
            5 | 6 => (2990, 1140),
            7 => (2120, 870),
            9 => (2627, 593),
            _ => return Err(PixelError::UnsupportedMatrix.into()),
        };
        let (w, h) = (width as usize, height as usize);
        let n = w * h;
        let cw = w.div_ceil(dx);
        let nc = cw * h.div_ceil(dy);
        let src = (1i64 << self.bit_depth) - 1;
        let dst = (1i64 << target.bit_depth) - 1;
        let read = |i: usize| {
            if self.bit_depth == 8 {
                i64::from(input[i])
            } else {
                let pair = [input[i * 2], input[i * 2 + 1]];
                i64::from(if self.layout == ColorLayout::RgbBe {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                })
            }
        };
        if self.bit_depth > 8 && (0..input.len() / 2).any(|i| read(i) > src) {
            return Err(PixelError::Layout.into());
        }
        let unit = 1i64 << (target.bit_depth - 8);
        let (black, white_span, chroma_span) = if target.full_range {
            (0, dst, dst)
        } else {
            (16 * unit, 219 * unit, 224 * unit)
        };
        let mut bytes = reserve_pixels(len)?;
        bytes.resize(len, 0);
        // At most four 12-bit samples, denominator weights <= 20000,
        // 12-bit scaling. All products including the offset fit in i64.
        let mut put = |i: usize, base: i64, numerator: i64, denominator: i64| {
            let rounded = (base * denominator + numerator + denominator / 2) / denominator;
            let v = rounded.clamp(0, dst) as u16;
            if target.bit_depth == 8 {
                bytes[i] = v as u8;
            } else {
                bytes[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
        };
        for y in (0..h).step_by(dy) {
            for x in (0..w).step_by(dx) {
                let (mut cb, mut cr, mut count) = (0, 0, 0);
                for row in y..(y + dy).min(h) {
                    for col in x..(x + dx).min(w) {
                        let i = row * w + col;
                        let channel = |k| read(self.rgb_index(i, k, n));
                        let (r, g, b) = (channel(0), channel(1), channel(2));
                        let luma = kr * r + (D - kr - kb) * g + kb * b;
                        put(i, black, luma * white_span, src * D);
                        if target.alpha {
                            let a = if self.alpha { channel(3) } else { src };
                            put(n + 2 * nc + i, 0, a * dst, src);
                        }
                        if count == 0 || downsampling == ChromaDownsampling::Average {
                            cb += b * D - luma;
                            cr += r * D - luma;
                            count += 1;
                        }
                    }
                }
                let at = n + (y / dy) * cw + x / dx;
                let midpoint = 128 * unit;
                put(at, midpoint, cb * chroma_span, 2 * (D - kb) * src * count);
                put(
                    at + nc,
                    midpoint,
                    cr * chroma_span,
                    2 * (D - kr) * src * count,
                );
            }
        }
        Ok(bytes)
    }
}
