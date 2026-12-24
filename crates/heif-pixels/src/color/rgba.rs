// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{coefficients, float_row, full_row, gbr_row, mono_row};
use crate::{Format, Nclx, PixelError, PlaneView};

/// How to pack stored coverage into interleaved RGBA. This does not change
/// the association of RGB with alpha, the native planes or HDR rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlphaPrecision {
    /// Use the original alpha codes, scaling once to the output range with
    /// rounding to nearest. Wide RGBA uses the greatest of 10, the colour
    /// depth and the alpha depth. Fixed RGBA8 always uses eight bits.
    #[default]
    Preserve,
    /// Match libheif 1.23.7. Truncate or repeat high bits to the colour depth
    /// first. For wide output from 8-bit colour, expand all channels to 10
    /// bits. This can discard low bits even when the result has room for them.
    Libheif,
}

impl AlphaPrecision {
    /// Convert coverage directly to the range of a fixed RGBA8 output.
    #[doc(hidden)]
    #[inline]
    pub fn alpha8(self, sample: u16, source: Format) -> u8 {
        match self {
            Self::Preserve => normalize(sample, source.bit_depth(), 8) as u8,
            Self::Libheif => source.rescale_alpha(sample, Format::I400) as u8,
        }
    }
}

// Only 8/10/12-bit input and output are supported. Use u32 for the product.
#[inline]
pub(super) fn normalize(value: u16, from: u8, to: u8) -> u16 {
    if from == to {
        return value;
    }
    let max = (1u32 << from) - 1;
    ((u32::from(value) * ((1u32 << to) - 1) + max / 2) / max) as u16
}

/// Interleaved RGBA8. The premultiplication flag describes the stored
/// samples. No premultiplication, unpremultiplication or blending is applied.
#[derive(Debug)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub source_color: Nclx,
    pub premultiplied: bool,
    pub rgba: Vec<u8>,
}

impl Format {
    /// Match libheif's Op_adjust_alpha_bit_depth. Alpha is a full-range
    /// unsigned code. Drop low bits to reduce precision or repeat high bits
    /// to increase it. Supported depths are close enough to need one repeat.
    #[doc(hidden)]
    #[inline]
    pub fn rescale_alpha(self, value: u16, target: Format) -> u16 {
        let from = self.bit_depth();
        let to = target.bit_depth();
        if to <= from {
            value >> (from - to)
        } else {
            let extra = to - from;
            (value << extra) | (value >> (from - extra))
        }
    }
}

impl PlaneView<'_> {
    /// Render RGB8 and attach the Y channel of an optional alpha picture.
    /// Alpha is a coverage value, so its NCLX range must not rescale it.
    #[doc(hidden)]
    pub fn to_rgba8(
        &self,
        alpha: Option<&PlaneView<'_>>,
        premultiplied: bool,
    ) -> Result<RgbaImage, PixelError> {
        self.to_rgba8_with_precision(alpha, premultiplied, AlphaPrecision::default())
    }

    /// As `to_rgba8` with explicit coverage quantization.
    #[doc(hidden)]
    pub fn to_rgba8_with_precision(
        &self,
        alpha: Option<&PlaneView<'_>>,
        premultiplied: bool,
        precision: AlphaPrecision,
    ) -> Result<RgbaImage, PixelError> {
        match self.format().bit_depth() {
            8 => self.rgba8_at_depth::<0>(alpha, premultiplied, precision),
            10 => self.rgba8_at_depth::<2>(alpha, premultiplied, precision),
            12 => self.rgba8_at_depth::<4>(alpha, premultiplied, precision),
            _ => Err(PixelError::Layout),
        }
    }

    // Like RGB24, reduce colour samples inside the row kernels. Do not
    // allocate intermediate RGB or reduced YUV frames to interleave alpha.
    fn rgba8_at_depth<const SHIFT: i32>(
        &self,
        alpha: Option<&PlaneView<'_>>,
        premultiplied: bool,
        precision: AlphaPrecision,
    ) -> Result<RgbaImage, PixelError> {
        let (width, height) = (self.width(), self.height());
        let fmt = self.format();
        if (alpha.is_none() && premultiplied)
            || alpha.is_some_and(|a| (a.width(), a.height()) != (width, height))
        {
            return Err(PixelError::Layout);
        }
        let source_color = self.source_color();
        let full = source_color.full_range;
        let bytes = fmt.bytes_per_sample();
        let div = fmt.chroma_divisor();
        let mono = fmt.plane_count() == 1;
        let gbr = fmt.chroma_id() == 3 && source_color.matrix == 0;
        let fixed_420 = fmt.chroma_divisor_y() == 2 && full;
        let coeffs = if mono || gbr {
            [0.; 4]
        } else {
            coefficients(source_color.matrix)?
        };
        let fixed = coeffs.map(|c| (c * 256.).round() as i32);
        let len = (width * height) as usize * 4;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(len).map_err(|_| PixelError::Limit)?;
        // All four channels will be written. Batch the first page touches
        // for medium frames as well as large ones.
        #[cfg(all(feature = "prefault", target_os = "linux", target_arch = "x86_64"))]
        crate::populate_pages(&mut rgba.spare_capacity_mut()[..len]);
        let mut temp = [0; 3 * 64];
        // Reuse a single row when coverage has more than eight bits. The
        // RGB and SIMD interleavers always see one byte per alpha sample.
        let mut reduced = if alpha.is_some_and(|a| a.format().bit_depth() > 8) {
            crate::reserve_pixels(width as usize)?
        } else {
            Vec::new()
        };
        #[cfg(target_arch = "x86_64")]
        let vector = fixed_420 && width >= 32 && super::vectorized();
        for iy in 0..height as usize {
            let y = self.row(0, iy).ok_or(PixelError::Layout)?;
            let cy = iy / fmt.chroma_divisor_y();
            let (u, v): (&[u8], &[u8]) = if mono {
                (&[], &[])
            } else {
                (
                    self.row(1, cy).ok_or(PixelError::Layout)?,
                    self.row(2, cy).ok_or(PixelError::Layout)?,
                )
            };
            let mask = if let Some(a) = alpha {
                let samples = a.row(0, iy).ok_or(PixelError::Layout)?;
                if a.format().bit_depth() == 8 {
                    Some(samples)
                } else {
                    reduced.clear();
                    reduced.extend(samples.chunks_exact(2).map(|word| {
                        let sample = u16::from_ne_bytes([word[0], word[1]]);
                        precision.alpha8(sample, a.format())
                    }));
                    Some(&reduced[..])
                }
            } else {
                None
            };
            let mut x = 0;
            #[cfg(target_arch = "x86_64")]
            if vector {
                // SAFETY: AVX2 is detected above. The kernel checks input
                // lengths and output capacity before writing complete blocks.
                x = unsafe {
                    super::avx2::fixed_blocks::<SHIFT, true>(&mut rgba, y, u, v, fixed, mask)
                };
            }
            if x == width as usize {
                continue;
            }
            let start = rgba.len();
            rgba.resize(start + (width as usize - x) * 4, 0);
            let out = &mut rgba[start..];
            // Full-range identity and grayscale need only interleaving.
            // Keep the mask branch outside the loop for autovectorization.
            if SHIFT == 0 && ((gbr && full) || mono) {
                let (r, b) = if gbr { (v, u) } else { (y, y) };
                let colors = out.chunks_exact_mut(4).zip(r).zip(y).zip(b);
                if let Some(a) = mask {
                    for ((((px, &r), &g), &b), &a) in colors.zip(a) {
                        px.copy_from_slice(&[r, g, b, a]);
                    }
                } else {
                    for (((px, &r), &g), &b) in colors {
                        px.copy_from_slice(&[r, g, b, 255]);
                    }
                }
                continue;
            }
            for (src, dst) in y[x * bytes..]
                .chunks(64 * bytes)
                .zip(out.chunks_mut(64 * 4))
            {
                let count = dst.len() / 4;
                let rgb = &mut temp[..count * 3];
                let cx = x / div * bytes;
                if mono {
                    mono_row::<SHIFT>(rgb, src);
                } else if gbr {
                    gbr_row::<SHIFT>(rgb, src, &u[cx..], &v[cx..], full);
                } else if fixed_420 {
                    full_row::<SHIFT>(rgb, src, &u[cx..], &v[cx..], fixed);
                } else if div == 2 {
                    float_row::<SHIFT, true>(rgb, src, &u[cx..], &v[cx..], coeffs, full);
                } else {
                    float_row::<SHIFT, false>(rgb, src, &u[cx..], &v[cx..], coeffs, full);
                }
                let alpha = mask.map_or(&[255; 64][..], |a| &a[x..]);
                for ((pixel, color), &a) in
                    dst.chunks_exact_mut(4).zip(rgb.chunks_exact(3)).zip(alpha)
                {
                    pixel.copy_from_slice(&[color[0], color[1], color[2], a]);
                }
                x += count;
            }
        }
        Ok(RgbaImage {
            width,
            height,
            source_color,
            premultiplied,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests;
