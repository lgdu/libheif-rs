// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

enum Source<'a> {
    Packed {
        alpha: bool,
        little_endian: bool,
        pixels: Option<(usize, &'a [u8])>,
    },
    Planar([&'a [u8]; 3]),
}

/// Borrowed RGB input before normalization into dense planes. Input packing
/// is independent of the on-disk [Interleave] selected on the resulting image.
pub struct RgbInput<'a> {
    width: u32,
    height: u32,
    depth: u16,
    source: Source<'a>,
    alpha: Option<&'a [u8]>,
}

const EXTRA_ALPHA: Error = Error::Invalid("separate alpha on interleaved RGB");

impl<'a> RgbInput<'a> {
    /// Declare RGB or RGBA input. Supply rows with [Self::set_interleaved].
    /// The byte order applies to right-aligned 9–16 bit samples only.
    pub fn interleaved(
        width: u32,
        height: u32,
        depth: u16,
        alpha: bool,
        little_endian: bool,
    ) -> Self {
        Self {
            width,
            height,
            depth,
            source: Source::Packed {
                alpha,
                little_endian,
                pixels: None,
            },
            alpha: None,
        }
    }

    /// Three dense planes in R, G, B order. 9–16 bit samples use LE words.
    pub fn planar(width: u32, height: u32, depth: u16, rgb: [&'a [u8]; 3]) -> Self {
        Self {
            width,
            height,
            depth,
            source: Source::Planar(rgb),
            alpha: None,
        }
    }

    /// Set the borrowed pixel rows. Stride is in bytes. The full buffer
    /// geometry and sample values are checked on conversion and encoding.
    pub fn set_interleaved(&mut self, stride: usize, data: &'a [u8]) -> Result<()> {
        let Source::Packed { pixels, .. } = &mut self.source else {
            return Err(Error::Invalid("interleaved pixels on planar RGB"));
        };
        *pixels = Some((stride, data));
        Ok(())
    }

    /// Add one dense plane matching the RGB depth in planar input only.
    pub fn add_alpha(&mut self, data: &'a [u8]) -> Result<()> {
        if matches!(self.source, Source::Packed { .. }) {
            return Err(EXTRA_ALPHA);
        }
        if self.alpha.is_some() {
            return Err(Error::Invalid("duplicate alpha"));
        }
        self.alpha = Some(data);
        Ok(())
    }

    pub fn has_separate_alpha(&self) -> bool {
        self.alpha.is_some()
    }

    /// Validate the source layout before accessing the caller's samples.
    pub fn to_image(&self) -> Result<Image> {
        let (w, h, d) = (self.width, self.height, self.depth);
        match self.source {
            Source::Packed {
                alpha,
                little_endian,
                pixels,
            } => {
                if self.alpha.is_some() {
                    return Err(EXTRA_ALPHA);
                }
                let (stride, data) = pixels.ok_or(Error::Invalid("missing RGB pixels"))?;
                if d == 8 {
                    Image::from_rgb8(w, h, alpha, stride, data)
                } else {
                    Image::from_rgb16(w, h, alpha, d, little_endian, stride, data)
                }
            }
            Source::Planar(rgb) => {
                if !(8..=16).contains(&d) {
                    return Err(Error::Unsupported("RGB channel depth"));
                }
                let mut layout = Layout::rgb(d, self.alpha.is_some());
                layout.interleave = Interleave::Component;
                let planes = rgb.into_iter().chain(self.alpha);
                let bytes = layout.plane_bytes(w, h)? / layout.components.len();
                if planes.clone().any(|p| p.len() != bytes) {
                    return Err(Error::Invalid("RGB plane size"));
                }
                if (9..16).contains(&d)
                    && planes.clone().any(|p| {
                        p.chunks_exact(2)
                            .any(|s| u16::from_le_bytes([s[0], s[1]]) >> d != 0)
                    })
                {
                    return Err(Error::Invalid("RGB sample exceeds declared depth"));
                }
                let mut image = layout.blank(w, h)?;
                for (out, src) in image.planes.iter_mut().zip(planes) {
                    out.copy_from_slice(src);
                }
                Ok(image)
            }
        }
    }

    /// Encode one uncompressed item from the declared RGB input.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.to_image()?.encode()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // libheif v1.23.7 tests/uncompressed_interleaved_alpha_plane{,_internal}.cc.
    const FORMATS: [(u16, bool, bool); 6] = [
        (8, false, true),
        (8, true, true),
        (10, false, true),
        (16, false, false),
        (10, true, true),
        (16, true, false),
    ];

    #[test]
    fn packed_alpha_after_pixels() {
        for (depth, alpha, little) in FORMATS {
            let bytes = usize::from(depth).div_ceil(8);
            let stride = 16 * (3 + usize::from(alpha)) * bytes;
            let rows = vec![0x02; 16 * stride];
            let separate = vec![0x02; 16 * 16 * bytes];
            let mut input = RgbInput::interleaved(16, 16, depth, alpha, little);
            input.set_interleaved(stride, &rows).unwrap();
            assert_eq!(input.add_alpha(&separate), Err(EXTRA_ALPHA));
            assert!(!input.has_separate_alpha());
            let image = Image::decode(&input.encode().unwrap()).unwrap();
            assert_eq!(image.planes.len(), 3 + usize::from(alpha));
            assert!(image.planes.iter().all(|p| p == &separate));
        }
    }

    #[test]
    fn packed_alpha_before_pixels() {
        let mut input = RgbInput::interleaved(16, 16, 8, false, true);
        assert_eq!(input.add_alpha(&[255; 256]), Err(EXTRA_ALPHA));
        assert!(!input.has_separate_alpha());
        assert!(input.to_image().is_err());
    }

    #[test]
    fn planar_alpha() {
        let mut input = RgbInput::planar(16, 16, 8, [&[0x80; 256]; 3]);
        input.add_alpha(&[0x80; 256]).unwrap();
        assert!(input.has_separate_alpha());
        assert!(input.add_alpha(&[0; 256]).is_err());
        assert!(input.set_interleaved(48, &[0; 768]).is_err());
        let image = Image::decode(&input.encode().unwrap()).unwrap();
        assert_eq!(image.planes, vec![vec![0x80; 256]; 4]);
    }

    #[test]
    fn packed_encoder_rechecks_internal_state() {
        for (depth, alpha, little) in FORMATS {
            let bytes = usize::from(depth).div_ceil(8);
            let stride = 16 * (3 + usize::from(alpha)) * bytes;
            let rows = vec![0; 16 * stride];
            let separate = vec![0; 16 * 16 * bytes];
            let mut input = RgbInput::interleaved(16, 16, depth, alpha, little);
            input.set_interleaved(stride, &rows).unwrap();
            input.alpha = Some(&separate);
            assert!(input.has_separate_alpha());
            assert_eq!(input.to_image(), Err(EXTRA_ALPHA));
            assert_eq!(input.encode(), Err(EXTRA_ALPHA));
        }
    }

    #[test]
    fn planar_input_depth_and_geometry() {
        let input = RgbInput::planar(1, 1, 10, [&[0xff, 3]; 3]);
        assert_eq!(input.to_image().unwrap().planes, vec![vec![0xff, 3]; 3]);
        for data in [&[0, 4][..], &[0][..]] {
            assert!(RgbInput::planar(1, 1, 10, [data; 3]).to_image().is_err());
        }
    }
}
