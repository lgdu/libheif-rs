// SPDX-License-Identifier: LGPL-3.0-or-later
//! Packed RGB compositing. Reference: libheif 1.23.7, color-conversion/alpha.cc.

use super::{AlphaMode, PixelError, RgbaImage, WideFormat, WideImage, check_size, read_word};
use crate::Image;

mod native;
pub use native::CompositeImage;

/// Opaque RGB colours in the same transfer function and primaries as the
/// image. Each component uses 0–65535. Its high bits supply the output code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// One colour for the whole image.
    Solid([u16; 3]),
    /// Alternate squares anchored to the top-left of the canvas.
    /// As in libheif, the top-left square uses `secondary`. A zero square
    /// size selects `primary` everywhere.
    Checkerboard {
        primary: [u16; 3],
        secondary: [u16; 3],
        square_size: u16,
    },
}

impl Background {
    /// White and light grey, using libheif's default colours and square size.
    pub const CHECKERBOARD: Self = Self::Checkerboard {
        primary: [u16::MAX; 3],
        secondary: [0xcccc; 3],
        square_size: 16,
    };

    /// Reduce both colours to BT.601 luma before reducing depth. Use this
    /// with [`CompositeMode::Libheif`] for RGB decoded from a monochrome
    /// source when emulating libheif's luma-only path.
    pub fn monochrome(self) -> Self {
        let gray = |rgb: [u16; 3]| {
            let [r, g, b] = rgb.map(u32::from);
            [((299 * r + 587 * g + 114 * b + 500) / 1000) as u16; 3]
        };
        match self {
            Self::Solid(rgb) => Self::Solid(gray(rgb)),
            Self::Checkerboard {
                primary,
                secondary,
                square_size,
            } => Self::Checkerboard {
                primary: gray(primary),
                secondary: gray(secondary),
                square_size,
            },
        }
    }

    fn at(self, x: u64, y: u64) -> [u16; 3] {
        match self {
            Self::Solid(rgb) => rgb,
            Self::Checkerboard {
                primary,
                secondary,
                square_size,
            } => {
                let size = u64::from(square_size);
                if size == 0 || ((x / size) ^ (y / size)) & 1 != 0 {
                    primary
                } else {
                    secondary
                }
            }
        }
    }
}

/// Arithmetic for RGBA flattening and image overlays. Both choices work on
/// stored codes without a transfer-function or colour-space conversion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompositeMode {
    /// Respect the association flag and round to nearest over the full range.
    /// Clamp overshooting premultiplied channels to coverage.
    #[default]
    SourceOver,
    /// Match libheif 1.23.7's planar RGB flattening step. This multiplies
    /// *all* inputs by alpha again, even premultiplied ones, and truncates
    /// by shifting by the bit depth. A fully opaque 255 thus becomes 254.
    /// A codec's colour conversions before or after this step can change
    /// the final values.
    ///
    /// Image overlays (`iovl`) use a different libheif operation. They
    /// ignore background alpha, multiply even associated colours, and
    /// divide by the maximum sample value (255 at 8 bits).
    Libheif,
}

impl CompositeMode {
    #[inline]
    fn blend(self, source: AlphaMode, rgba: [u16; 4], bg: [u16; 3], bits: u8) -> [u16; 3] {
        let a = u32::from(rgba[3]);
        let max = (1u32 << bits) - 1;
        std::array::from_fn(|i| {
            let c = u32::from(rgba[i]);
            let back = u32::from(bg[i] >> (16 - bits)) * (max - a);
            let code = match self {
                Self::Libheif => (c * a + back) >> bits,
                Self::SourceOver => {
                    let front = match source {
                        AlphaMode::Straight => c * a,
                        AlphaMode::Premultiplied => c.min(a) * max,
                    };
                    (front + back + max / 2) / max
                }
            };
            code as u16
        })
    }
}

impl RgbaImage {
    /// Consume RGBA8 and compact it into RGB8 in place with
    /// [`CompositeMode::SourceOver`]. Uses this image's premultiplication flag.
    pub fn composite(self, background: Background) -> Result<Image, PixelError> {
        self.composite_with_mode(background, CompositeMode::SourceOver)
    }

    /// Like [`Self::composite`], with the displayed tile origin (x, y) in
    /// the full canvas so a checkerboard remains continuous across tiles.
    pub fn composite_at(
        self,
        background: Background,
        origin: (u32, u32),
    ) -> Result<Image, PixelError> {
        self.composite_with_mode_at(background, CompositeMode::SourceOver, origin)
    }

    /// Like [`Self::composite`], with explicit compositing arithmetic.
    pub fn composite_with_mode(
        self,
        background: Background,
        mode: CompositeMode,
    ) -> Result<Image, PixelError> {
        self.composite_with_mode_at(background, mode, (0, 0))
    }

    /// Like [`Self::composite_at`], with explicit compositing arithmetic.
    pub fn composite_with_mode_at(
        self,
        background: Background,
        mode: CompositeMode,
        origin: (u32, u32),
    ) -> Result<Image, PixelError> {
        check_size(self.width, self.height, 4, self.rgba.len())?;
        let source = AlphaMode::from(self.premultiplied);
        let mut rgb = self.rgba;
        let width = self.width as usize;
        // Read a complete pixel before compacting. The next source starts
        // beyond the end of this write, including in the first row.
        for y in 0..self.height as usize {
            for x in 0..width {
                let i = y * width + x;
                let p = std::array::from_fn(|j| u16::from(rgb[4 * i + j]));
                let out = mode.blend(
                    source,
                    p,
                    background.at(
                        u64::from(origin.0) + x as u64,
                        u64::from(origin.1) + y as u64,
                    ),
                    8,
                );
                rgb[3 * i..3 * i + 3].copy_from_slice(&out.map(|c| c as u8));
            }
        }
        rgb.truncate(rgb.len() / 4 * 3);
        Ok(Image {
            width: self.width,
            height: self.height,
            source_color: self.source_color,
            rgb,
        })
    }
}

impl WideImage {
    /// Consume wide RGBA and compact it into RGB in place, keeping bit depth
    /// and byte order. Use the decoder's association flag via `AlphaMode::from`.
    pub fn composite(self, source: AlphaMode, background: Background) -> Result<Self, PixelError> {
        self.composite_with_mode(source, background, CompositeMode::SourceOver)
    }

    /// Like [`Self::composite`], with the displayed tile origin (x, y) in
    /// the full canvas so a checkerboard remains continuous across tiles.
    pub fn composite_at(
        self,
        source: AlphaMode,
        background: Background,
        origin: (u32, u32),
    ) -> Result<Self, PixelError> {
        self.composite_with_mode_at(source, background, CompositeMode::SourceOver, origin)
    }

    /// Like [`Self::composite`], with explicit compositing arithmetic.
    /// RGB-only buffers, wrong lengths and out-of-range codes are rejected.
    pub fn composite_with_mode(
        self,
        source: AlphaMode,
        background: Background,
        mode: CompositeMode,
    ) -> Result<Self, PixelError> {
        self.composite_with_mode_at(source, background, mode, (0, 0))
    }

    /// Like [`Self::composite_at`], with explicit compositing arithmetic.
    pub fn composite_with_mode_at(
        mut self,
        source: AlphaMode,
        background: Background,
        mode: CompositeMode,
        origin: (u32, u32),
    ) -> Result<Self, PixelError> {
        let (le, _) = self.checked_rgba()?;
        let width = self.width as usize;
        for y in 0..self.height as usize {
            for x in 0..width {
                let i = y * width + x;
                let p = std::array::from_fn(|j| read_word(&self.bytes[8 * i + 2 * j..], le));
                let out = mode.blend(
                    source,
                    p,
                    background.at(
                        u64::from(origin.0) + x as u64,
                        u64::from(origin.1) + y as u64,
                    ),
                    self.bit_depth,
                );
                for (j, c) in out.into_iter().enumerate() {
                    let word = if le { c.to_le_bytes() } else { c.to_be_bytes() };
                    let start = 6 * i + 2 * j;
                    self.bytes[start..start + 2].copy_from_slice(&word);
                }
            }
        }
        self.bytes.truncate(self.bytes.len() / 8 * 6);
        self.format = if le {
            WideFormat::RgbLe
        } else {
            WideFormat::RgbBe
        };
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ENCODE_COLOR;
    use AlphaMode::{Premultiplied, Straight};

    fn rgba8(premultiplied: bool, width: u32, height: u32, rgba: Vec<u8>) -> RgbaImage {
        RgbaImage {
            width,
            height,
            rgba,
            source_color: ENCODE_COLOR,
            premultiplied,
        }
    }

    #[test]
    fn all_8bit_pairs_reuse_storage_and_respect_alpha_association() {
        let bg = Background::Solid([0x8080, 0xff00, 0]);
        for prem in [false, true] {
            let codes = (0..=255u8)
                .flat_map(|a| (0..=255u8).flat_map(move |v| [v, v, v, a]))
                .collect::<Vec<_>>();
            let ptr = codes.as_ptr();
            let out = rgba8(prem, 256, 256, codes).composite(bg).unwrap();
            assert_eq!(out.rgb.as_ptr(), ptr);
            assert_eq!(
                (out.width, out.height, out.source_color),
                (256, 256, ENCODE_COLOR)
            );
            assert_eq!(out.rgb.len(), 3 * 65536);
            for (i, rgb) in out.rgb.chunks_exact(3).enumerate() {
                let alpha = (i / 256) as f64;
                let code = (i % 256) as f64;
                let contrib = if prem {
                    code.min(alpha)
                } else {
                    code * alpha / 255.
                };
                let expected =
                    [128., 255., 0.].map(|b| (contrib + b * (1. - alpha / 255.)).round() as u8);
                assert_eq!(rgb, expected);
            }
        }
    }

    #[test]
    fn libheif_reapplies_coverage_and_truncates_even_at_full_opacity() {
        let input = vec![128, 0, 0, 128, 255, 1, 0, 255, 0, 0, 0, 0];
        let white = Background::Solid([u16::MAX; 3]);
        for prem in [false, true] {
            let im = rgba8(prem, 3, 1, input.clone());
            let out = im
                .composite_with_mode(white, CompositeMode::Libheif)
                .unwrap();
            assert_eq!(out.rgb, [190, 126, 126, 254, 0, 0, 254, 254, 254]);
        }
        let out = rgba8(true, 3, 1, input).composite(white).unwrap();
        assert_eq!(out.rgb, [255, 127, 127, 255, 1, 0, 255, 255, 255]);
    }

    #[test]
    fn checkerboard_starts_with_secondary_and_clips_both_edges() {
        let primary = [0xff00, 0x01ff, 0xf0fe];
        let secondary = [0x2345, 0x6789, 0xabcd];
        let render = |square_size| {
            rgba8(false, 5, 3, vec![0; 60])
                .composite(Background::Checkerboard {
                    primary,
                    secondary,
                    square_size,
                })
                .unwrap()
                .rgb
        };
        let p = primary.map(|v| (v >> 8) as u8);
        let s = secondary.map(|v| (v >> 8) as u8);
        assert_eq!(render(0), p.repeat(15));
        assert_eq!(render(u16::MAX), s.repeat(15));
        assert_eq!(
            render(2),
            [s, s, p, p, s, s, s, p, p, s, p, p, s, s, p].concat()
        );
        let red = Background::Solid([65535, 0, 0]);
        assert_eq!(red.monochrome(), Background::Solid([19595; 3]));
        assert_eq!(
            Background::CHECKERBOARD.monochrome(),
            Background::CHECKERBOARD
        );
    }

    #[test]
    fn non_aligned_tiles_use_the_display_origin_without_checker_seams() {
        let bg = Background::Checkerboard {
            primary: [0x1324; 3],
            secondary: [0x78fc; 3],
            square_size: 7,
        };
        let render = |w, h, x, y| {
            let count = (w * h) as usize;
            let rgba = rgba8(false, w, h, [120, 128, 140, 57].repeat(count));
            let rgb = rgba.composite_at(bg, (x, y)).unwrap().rgb;
            let wide = WideImage {
                width: w,
                height: h,
                source_color: ENCODE_COLOR,
                bit_depth: 10,
                format: WideFormat::RgbaBe,
                bytes: [511u16, 430, 24, 500]
                    .map(u16::to_be_bytes)
                    .concat()
                    .repeat(count),
            };
            let wide = wide
                .composite_with_mode_at(Premultiplied, bg, CompositeMode::Libheif, (x, y))
                .unwrap();
            (rgb, wide.bytes)
        };
        let (full8, full10) = render(29, 23, 0, 0);
        for (x, w) in [(0, 11), (11, 18)] {
            for (y, h) in [(0, 13), (13, 10)] {
                let (part8, part10) = render(w, h, x, y);
                for (full, part, bpp) in [(&full8, &part8, 3), (&full10, &part10, 6)] {
                    for (dy, row) in part.chunks_exact(w as usize * bpp).enumerate() {
                        let pos = ((y as usize + dy) * 29 + x as usize) * bpp;
                        assert_eq!(row, &full[pos..pos + row.len()]);
                    }
                }
            }
        }
        let m = u32::MAX;
        assert_eq!(render(9, 8, m, m), render(9, 8, m % 14, m % 14));
    }

    fn wide(format: WideFormat, bit_depth: u8, bytes: Vec<u8>) -> WideImage {
        WideImage {
            width: 2,
            height: 1,
            source_color: ENCODE_COLOR,
            bit_depth,
            format,
            bytes,
        }
    }

    #[test]
    fn wide_preserves_word_order_and_handles_overshoot_at_zero_coverage() {
        let bg = Background::Solid([0xabcd, 0x5678, 0xdef0]);
        for bits in [10, 12] {
            for le in [true, false] {
                let pack = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
                let max = (1 << bits) - 1;
                let pixels = [57, 98, 36, 0, 11, 333, 777, max].map(pack).concat();
                let ptr = pixels.as_ptr();
                let layout = if le {
                    WideFormat::RgbaLe
                } else {
                    WideFormat::RgbaBe
                };
                let out = wide(layout, bits, pixels)
                    .composite(Premultiplied, bg)
                    .unwrap();
                assert_eq!(
                    out.format,
                    if le {
                        WideFormat::RgbLe
                    } else {
                        WideFormat::RgbBe
                    }
                );
                assert_eq!(out.bit_depth, bits);
                assert_eq!(out.bytes.as_ptr(), ptr);
                let [r, g, b] = [0xabcdu16, 0x5678, 0xdef0].map(|v| v >> (16 - bits));
                assert_eq!(out.bytes, [r, g, b, 11, 333, 777].map(pack).concat());
            }
        }
    }

    #[test]
    fn bad_layouts_and_invalid_wide_codes_are_rejected() {
        for (width, height, len) in [(0, 2, 0), (1, 1, 3), (1, 1, 5), (u32::MAX, 2, 1)] {
            assert!(
                rgba8(false, width, height, vec![0; len])
                    .composite(Background::CHECKERBOARD)
                    .is_err()
            );
        }
        for im in [
            wide(WideFormat::RgbBe, 10, vec![0; 12]),
            wide(WideFormat::RgbaBe, 16, vec![0; 16]),
            wide(WideFormat::RgbaBe, 12, vec![0; 15]),
            wide(WideFormat::RgbaLe, 10, vec![255; 16]),
        ] {
            assert!(matches!(
                im.composite(Straight, Background::CHECKERBOARD),
                Err(PixelError::Layout)
            ));
        }
    }
}
