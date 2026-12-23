// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit sample conversion, separate from the container's prem flag.
use crate::{MAX_PIXELS, PixelError, RgbaImage, WideFormat, WideImage};

mod background;
pub use background::{Background, CompositeImage, CompositeMode};

/// How RGB values relate to the stored coverage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlphaMode {
    /// RGB is independent of coverage, including at fully transparent pixels.
    Straight,
    /// Each RGB value already includes the coverage factor.
    Premultiplied,
}

impl From<bool> for AlphaMode {
    fn from(premultiplied: bool) -> Self {
        if premultiplied {
            Self::Premultiplied
        } else {
            Self::Straight
        }
    }
}

/// Recover an unassociated code using coverage at its own precision.
/// Decoded colour can exceed alpha after lossy compression. Saturate it.
/// Products plus half the divisor fit in u32 even for 16-bit inputs.
#[inline]
#[doc(hidden)]
pub fn unpremultiply_sample(c: u16, a: u16, color_max: u16, alpha_max: u16) -> u16 {
    if a == 0 {
        return 0;
    }
    let a = u32::from(a);
    ((u32::from(c) * u32::from(alpha_max) + a / 2) / a).min(u32::from(color_max)) as u16
}

#[inline]
fn convert(c: u16, a: u16, max: u16, target: AlphaMode) -> u16 {
    match target {
        AlphaMode::Straight => unpremultiply_sample(c, a, max, max),
        AlphaMode::Premultiplied => {
            let max = u32::from(max);
            ((u32::from(c) * u32::from(a) + max / 2) / max) as u16
        }
    }
}

fn check_size(w: u32, h: u32, stride: usize, len: usize) -> Result<(), PixelError> {
    match w.checked_mul(h) {
        Some(n @ 1..=MAX_PIXELS) if n as usize * stride == len => Ok(()),
        _ => Err(PixelError::Layout),
    }
}

impl RgbaImage {
    /// Convert RGB8 in place and update the premultiplication flag. Arithmetic
    /// operates on the stored codes with rounding to nearest, without transfer
    /// conversion or blending. Zero coverage loses colour on conversion.
    /// Requesting the current mode preserves every code, even hidden RGB.
    pub fn convert_alpha(&mut self, target: AlphaMode) -> Result<(), PixelError> {
        check_size(self.width, self.height, 4, self.rgba.len())?;
        if AlphaMode::from(self.premultiplied) == target {
            return Ok(());
        }
        for p in self.rgba.chunks_exact_mut(4) {
            let alpha = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = convert(u16::from(*c), alpha, 255, target) as u8;
            }
        }
        self.premultiplied = target == AlphaMode::Premultiplied;
        Ok(())
    }
}

fn read_word(b: &[u8], le: bool) -> u16 {
    if le {
        u16::from_le_bytes([b[0], b[1]])
    } else {
        u16::from_be_bytes([b[0], b[1]])
    }
}

impl WideImage {
    fn checked_rgba(&self) -> Result<(bool, u16), PixelError> {
        let le = match self.format {
            WideFormat::RgbaLe => true,
            WideFormat::RgbaBe => false,
            _ => return Err(PixelError::Layout),
        };
        check_size(self.width, self.height, 8, self.bytes.len())?;
        if !matches!(self.bit_depth, 10 | 12) {
            return Err(PixelError::Layout);
        }
        let max = (1u16 << self.bit_depth) - 1;
        if self.bytes.chunks_exact(2).any(|b| read_word(b, le) > max) {
            return Err(PixelError::Layout);
        }
        Ok((le, max))
    }

    /// Convert wide RGBA codes in place at their effective depth. Pass the
    /// association flag returned by the decoder as `AlphaMode::from(flag)`
    /// and keep the new mode alongside the image. RGB-only buffers, wrong
    /// lengths and out-of-range samples fail before any writes.
    pub fn convert_alpha(
        &mut self,
        source: AlphaMode,
        target: AlphaMode,
    ) -> Result<(), PixelError> {
        let (le, max) = self.checked_rgba()?;
        if source != target {
            for p in self.bytes.chunks_exact_mut(8) {
                let a = read_word(&p[6..], le);
                for word in p[..6].chunks_exact_mut(2) {
                    let c = convert(read_word(word, le), a, max, target);
                    let out = if le { c.to_le_bytes() } else { c.to_be_bytes() };
                    word.copy_from_slice(&out);
                }
            }
        }
        Ok(())
    }
}

impl AlphaMode {
    /// Convert a tightly packed linear RGBA16 little-endian buffer in place
    /// from this mode to `target`. RGB headroom and alpha codes are unchanged
    /// by the choice of scale. The length must be a multiple of eight bytes.
    pub fn convert_rgba16_le(self, data: &mut [u8], target: Self) -> Result<(), PixelError> {
        if data.len() % 8 != 0 {
            return Err(PixelError::Layout);
        }
        if self != target {
            for p in data.chunks_exact_mut(8) {
                let a = u16::from_le_bytes([p[6], p[7]]);
                for word in p[..6].chunks_exact_mut(2) {
                    let c = convert(u16::from_le_bytes([word[0], word[1]]), a, u16::MAX, target);
                    word.copy_from_slice(&c.to_le_bytes());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::AlphaMode::{Premultiplied, Straight};
    use super::*;

    #[test]
    fn all_8_bit_pairs_clamp_round_and_preserve_hidden_colours_on_noop() {
        let mut image = RgbaImage {
            width: 256,
            height: 256,
            source_color: crate::ENCODE_COLOR,
            premultiplied: false,
            rgba: (0..=255u8)
                .flat_map(|a| (0..=255u8).flat_map(move |v| [v, 0, 255, a]))
                .collect(),
        };
        let input = image.rgba.clone();
        image.convert_alpha(Straight).unwrap();
        assert_eq!(input, image.rgba);
        image.convert_alpha(Premultiplied).unwrap();
        assert!(image.premultiplied);
        for (src, out) in input.chunks_exact(4).zip(image.rgba.chunks_exact(4)) {
            let c = (f64::from(src[0]) * f64::from(src[3]) / 255.).round() as u8;
            assert_eq!(out, &[c, 0, src[3], src[3]]);
        }
        image.rgba.copy_from_slice(&input);
        image.convert_alpha(Straight).unwrap();
        assert!(!image.premultiplied);
        for (src, out) in input.chunks_exact(4).zip(image.rgba.chunks_exact(4)) {
            let a = src[3];
            let c = if a == 0 {
                0
            } else {
                (f64::from(src[0]) * 255. / f64::from(a)).round() as u8
            };
            assert_eq!(out, &[c, 0, if a == 0 { 0 } else { 255 }, a]);
        }
        image.rgba.pop();
        let before = image.rgba.clone();
        assert!(image.convert_alpha(Premultiplied).is_err());
        assert_eq!(before, image.rgba);
        assert!(!image.premultiplied);
    }

    #[test]
    fn wide_invalid_samples_are_rejected_before_the_first_write() {
        for format in [WideFormat::RgbaLe, WideFormat::RgbaBe] {
            let pack = |code: u16| {
                if format == WideFormat::RgbaLe {
                    code.to_le_bytes()
                } else {
                    code.to_be_bytes()
                }
            };
            for depth in [10, 12] {
                let max = (1u16 << depth) - 1;
                let data = [max, 0, max, 1, 0, 1, 2, max + 1]
                    .into_iter()
                    .flat_map(pack)
                    .collect::<Vec<_>>();
                let mut image = WideImage {
                    width: 2,
                    height: 1,
                    bit_depth: depth,
                    format,
                    source_color: crate::ENCODE_COLOR,
                    bytes: data.clone(),
                };
                assert!(image.convert_alpha(Straight, Premultiplied).is_err());
                assert_eq!(image.bytes, data);
                image.bytes[14..].copy_from_slice(&pack(max));
                let valid = image.bytes.clone();
                image.convert_alpha(Straight, Premultiplied).unwrap();
                assert_eq!(image.bytes[..2], pack(1));
                image.convert_alpha(Premultiplied, Straight).unwrap();
                assert_eq!(image.bytes, valid);
                image.format = WideFormat::RgbBe;
                assert!(image.convert_alpha(Straight, Premultiplied).is_err());
            }
        }
    }

    #[test]
    fn linear_word_endpoints_and_invalid_tail() {
        let mut bytes: Vec<_> = [65535u16, 0, 65535, 1, 65535, 32768, 0, 65535]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let before = bytes.clone();
        assert!(
            Straight
                .convert_rgba16_le(&mut bytes[..15], Premultiplied)
                .is_err()
        );
        assert_eq!(bytes, before);
        Straight
            .convert_rgba16_le(&mut bytes, Premultiplied)
            .unwrap();
        assert_eq!(&bytes[..8], &[1, 0, 0, 0, 1, 0, 1, 0]);
        Premultiplied
            .convert_rgba16_le(&mut bytes, Straight)
            .unwrap();
        assert_eq!(bytes, before);
        assert_eq!(unpremultiply_sample(1, 2, 1023, 255), 128);
        assert_eq!(unpremultiply_sample(65535, 1, 1023, 65535), 1023);
    }
}
