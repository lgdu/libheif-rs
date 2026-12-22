// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{coefficients, float_row, full_row, gbr_row, mono_row};
use crate::{Format, Nclx, PixelError, PlaneView, reserve_pixels};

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

impl PlaneView<'_> {
    /// Render RGB8 and attach the Y channel of an optional alpha picture.
    /// Alpha is a coverage value, so its NCLX range must not rescale it.
    #[doc(hidden)]
    pub fn to_rgba8(
        &self,
        alpha: Option<&PlaneView<'_>>,
        premultiplied: bool,
    ) -> Result<RgbaImage, PixelError> {
        let (width, height) = (self.width(), self.height());
        let fmt = self.format();
        if fmt.bit_depth() != 8
            || (alpha.is_none() && premultiplied)
            || alpha.is_some_and(|a| {
                a.format().bit_depth() != 8 || (a.width(), a.height()) != (width, height)
            })
        {
            return Err(PixelError::Layout);
        }
        let source_color = self.source_color();
        let full = source_color.full_range;
        let gbr = fmt == Format::I444 && source_color.matrix == 0;
        let coeffs = if fmt == Format::I400 || gbr {
            [0.; 4]
        } else {
            coefficients(source_color.matrix)?
        };
        let fixed = coeffs.map(|c| (c * 256.).round() as i32);
        let len = (width * height) as usize * 4;
        let mut rgba = reserve_pixels(len)?;
        let mut temp = [0; 3 * 64];
        for iy in 0..height as usize {
            let y = self.row(0, iy).ok_or(PixelError::Layout)?;
            let cy = iy / fmt.chroma_divisor_y();
            let (u, v): (&[u8], &[u8]) = if fmt == Format::I400 {
                (&[], &[])
            } else {
                (
                    self.row(1, cy).ok_or(PixelError::Layout)?,
                    self.row(2, cy).ok_or(PixelError::Layout)?,
                )
            };
            let mask = alpha
                .map(|a| a.row(0, iy).ok_or(PixelError::Layout))
                .transpose()?;
            for (i, src) in y.chunks(64).enumerate() {
                let x = i * 64;
                let rgb = &mut temp[..src.len() * 3];
                if fmt == Format::I400 {
                    mono_row::<0>(rgb, src);
                } else if gbr {
                    gbr_row::<0>(rgb, src, &u[x..], &v[x..], full);
                } else if fmt == Format::I420 && full {
                    full_row::<0>(rgb, src, &u[x / 2..], &v[x / 2..], fixed);
                } else if fmt.chroma_divisor() == 2 {
                    float_row::<0, true>(rgb, src, &u[x / 2..], &v[x / 2..], coeffs, full);
                } else {
                    float_row::<0, false>(rgb, src, &u[x..], &v[x..], coeffs, full);
                }
                for (j, pixel) in rgb.chunks_exact(3).enumerate() {
                    rgba.extend_from_slice(&[
                        pixel[0],
                        pixel[1],
                        pixel[2],
                        mask.map_or(255, |a| a[x + j]),
                    ]);
                }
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
