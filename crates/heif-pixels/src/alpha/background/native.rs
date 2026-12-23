// SPDX-License-Identifier: LGPL-3.0-or-later
//! Reproduce libheif v1.23.7's default full-range 1/13/6 RGB decode route.
//! See color-conversion/{alpha,rgb2rgb,rgb2yuv,yuv2rgb}.cc, © Dirk Farin.
use super::{AlphaMode, Background, CompositeMode};
use crate::{
    AlphaImage, ENCODE_COLOR, Format, Image, PixelError, WideFormat, WideImage, color, i420,
    reserve_pixels, valid_ten, valid_twelve,
};

/// Opaque output of [`AlphaImage::composite_libheif`] at the source bit depth.
#[derive(Debug)]
pub enum CompositeImage {
    Rgb8(Image),
    /// 10 or 12 bits in little-endian RGB words.
    Wide(WideImage),
}

impl AlphaImage {
    /// Reproduce libheif 1.23.7 decoding to packed RGB with a background.
    /// Requires the same 8/10/12-bit depth on both inputs and full-range
    /// 1/13/6 NCLX. Monochrome uses background luma. Colour conversion
    /// includes the original YCbCr round trip and chroma resampling.
    ///
    /// In compatibility mode 8-bit 4:2:2 and 4:4:4 drop alpha, ignoring
    /// the requested background. For the other layouts the reference
    /// multiplies even premultiplied RGB by coverage once more.
    /// For ordinary source-over rendering, use [`crate::RgbaImage::composite`]
    /// or [`WideImage::composite`] on the decoded RGBA instead.
    pub fn composite_libheif(&self, background: Background) -> Result<CompositeImage, PixelError> {
        let image = &self.color;
        image.validate()?;
        let (width, height, source_color) = (image.width, image.height, image.source_color);
        if source_color != ENCODE_COLOR {
            return Err(PixelError::UnsupportedMatrix);
        }
        let bits = image.format.bit_depth();
        let step = image.format.bytes_per_sample();
        let count = width as usize * height as usize;
        if self.alpha_bit_depth != bits
            || self.alpha.len() != count * step
            || bits == 10 && !valid_ten(&self.alpha)
            || bits == 12 && !valid_twelve(&self.alpha)
        {
            return Err(PixelError::Layout);
        }
        let mut bytes = reserve_pixels(3 * count * step)?;
        bytes.resize(3 * count * step, 0);
        self.composite_blocks(background, &mut bytes)?;
        Ok(if bits == 8 {
            CompositeImage::Rgb8(Image {
                width,
                height,
                source_color,
                rgb: bytes,
            })
        } else {
            CompositeImage::Wide(WideImage {
                width,
                height,
                source_color,
                format: WideFormat::RgbLe,
                bit_depth: bits,
                bytes,
            })
        })
    }

    fn composite_blocks(&self, bg: Background, out: &mut [u8]) -> Result<(), PixelError> {
        let image = &self.color;
        let (w, h) = (image.width as usize, image.height as usize);
        let fmt = image.format;
        let (dx, dy) = (fmt.chroma_divisor(), fmt.chroma_divisor_y());
        let (cw, ch) = fmt.chroma_dimensions(image.width, image.height);
        let bits = fmt.bit_depth();
        let max = (1u16 << bits) - 1;
        let mid = f32::from(1u16 << (bits - 1));
        let [r, gu, gv, b] = color::coefficients(image.source_color.matrix)?;
        let fixed = [r, gu, gv, b].map(|v| (v * 256.).round() as i32);
        let clip = |v: f32| ((v + 0.5) as u16).min(max);
        let rgb =
            |y: f32, cb: f32, cr: f32| [y + r * cr, y + gu * cb + gv * cr, y + b * cb].map(clip);
        let sample = |bytes: &[u8], i: usize| {
            if bits == 8 {
                u16::from(bytes[i])
            } else {
                u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])
            }
        };
        let mut write = |i: usize, p: [u16; 3]| {
            if bits == 8 {
                out[3 * i..3 * i + 3].copy_from_slice(&p.map(|v| v as u8));
            } else {
                out[6 * i..6 * i + 6].copy_from_slice(p.map(u16::to_le_bytes).as_flattened());
            }
        };
        let mono = fmt.plane_count() == 1;
        let bg = if mono { bg.monochrome() } else { bg };
        let skip = matches!(fmt, Format::I422 | Format::I444);
        let code = |i| f32::from(sample(&image.bytes, i));
        // One full chroma cell is enough scratch to carry both conversions.
        for y in (0..h).step_by(dy) {
            for x in (0..w).step_by(dx) {
                let offset = w * h + y / dy * cw + x / dx;
                let (u, v) = if mono {
                    (0., 0.)
                } else {
                    (code(offset) - mid, code(offset + cw * ch) - mid)
                };
                let mut block = [[0.; 3]; 4];
                for row in 0..dy {
                    for col in 0..dx {
                        // A final partial cell repeats the last displayed sample.
                        let (px, py) = ((x + col).min(w - 1), (y + row).min(h - 1));
                        let i = py * w + px;
                        let [r, g, b] = rgb(code(i), u, v);
                        if skip {
                            write(i, [r, g, b]);
                            continue;
                        }
                        let blended = CompositeMode::Libheif.blend(
                            AlphaMode::from(self.premultiplied),
                            [r, g, b, sample(&self.alpha, i)],
                            bg.at(px as u64, py as u64),
                            bits,
                        );
                        if mono {
                            write(i, blended);
                        } else {
                            block[row * dx + col] = blended.map(f32::from);
                        }
                    }
                }
                if skip || mono {
                    continue;
                }
                // 4:2:0 centres chroma over four RGB samples. 4:2:2
                // takes the left sample, 4:4:4 has no subsampling.
                let chroma = if dy == 2 {
                    std::array::from_fn(|c| {
                        (block[0][c] + block[1][c] + block[2][c] + block[3][c]) * 0.25
                    })
                } else {
                    block[0]
                };
                let dot = |p: [f32; 3], k: [f32; 3]| p[0] * k[0] + p[1] * k[1] + p[2] * k[2];
                let [u, v] =
                    [i420::U, i420::V].map(|k| f32::from(clip(dot(chroma, k) + mid)) - mid);
                for row in 0..dy.min(h - y) {
                    for col in 0..dx.min(w - x) {
                        let luma = clip(dot(block[row * dx + col], i420::Y));
                        let p = if bits == 8 {
                            // The final RGB24 conversion for 4:2:0 uses fixed-point offsets.
                            let (u, v) = (u as i32, v as i32);
                            let [r, gu, gv, b] = fixed;
                            [r * v, gu * u + gv * v, b * u]
                                .map(|d| (i32::from(luma) + ((d + 128) >> 8)).clamp(0, 255) as u16)
                        } else {
                            rgb(f32::from(luma), u, v)
                        };
                        write((y + row) * w + x + col, p);
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlanarImage;

    fn neutral(format: Format, w: u32, h: u32) -> AlphaImage {
        let bits = format.bit_depth();
        let c = 1u16 << (bits - 1);
        let n = (w * h) as usize;
        let (cw, ch) = format.chroma_dimensions(w, h);
        let samples = n + if format.plane_count() == 1 {
            0
        } else {
            2 * cw * ch
        };
        let fill = |v: u16, n| {
            if bits == 8 {
                vec![v as u8; n]
            } else {
                v.to_le_bytes().repeat(n)
            }
        };
        AlphaImage {
            color: PlanarImage {
                width: w,
                height: h,
                source_color: ENCODE_COLOR,
                format,
                bytes: fill(c, samples),
            },
            alpha: fill(0, n),
            alpha_bit_depth: bits,
            premultiplied: false,
        }
    }

    #[test]
    fn native_reference_keeps_the_original_packed_rgb8_bypass() {
        let white = Background::Solid([65535; 3]);
        for fmt in [Format::I400, Format::I420, Format::I422, Format::I444] {
            let im = neutral(fmt, 5, 3);
            let CompositeImage::Rgb8(out) = im.composite_libheif(white).unwrap() else {
                panic!()
            };
            let code = if matches!(fmt, Format::I422 | Format::I444) {
                128
            } else {
                254
            };
            assert_eq!(out.rgb, vec![code; 5 * 3 * 3]);
        }
    }

    #[test]
    fn wide_odd_chroma_edges_repeat_last_visible_sample() {
        for fmt in [Format::I420p10, Format::I420p12] {
            let im = neutral(fmt, 5, 3);
            let bg = Background::Checkerboard {
                primary: [500, 125, 300],
                secondary: [61784, 0, 34526],
                square_size: 1,
            };
            let CompositeImage::Wide(out) = im.composite_libheif(bg).unwrap() else {
                panic!()
            };
            assert_eq!(
                (out.width, out.height, out.format, out.bit_depth),
                (5, 3, WideFormat::RgbLe, fmt.bit_depth())
            );
            let mono_cell = neutral(fmt, 1, 1);
            let CompositeImage::Wide(edge) = mono_cell.composite_libheif(bg).unwrap() else {
                panic!()
            };
            assert_eq!(&out.bytes[14 * 6..], edge.bytes.as_slice());
        }
    }

    #[test]
    fn reject_ambiguous_or_malformed_native_inputs() {
        let mut im = neutral(Format::I444p12, 1, 1);
        im.color.source_color.full_range = false;
        assert!(matches!(
            im.composite_libheif(Background::CHECKERBOARD),
            Err(PixelError::UnsupportedMatrix)
        ));
        im.color.source_color = ENCODE_COLOR;
        im.alpha_bit_depth = 10;
        assert!(im.composite_libheif(Background::CHECKERBOARD).is_err());
        im.alpha_bit_depth = 12;
        im.alpha[1] = 0xff;
        assert!(im.composite_libheif(Background::CHECKERBOARD).is_err());
        im.alpha.pop();
        assert!(im.composite_libheif(Background::CHECKERBOARD).is_err());
        im.alpha.push(0);
        im.color.bytes.pop();
        assert!(im.composite_libheif(Background::CHECKERBOARD).is_err());
    }
}
