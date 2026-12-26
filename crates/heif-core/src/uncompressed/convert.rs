// SPDX-License-Identifier: LGPL-3.0-or-later
//! Native uncompressed component conversions. Packed word output is little-endian.
use super::*;
use storage::zero;

const CONVERSION: Error = Error::Unsupported("uncompressed colour conversion");

fn read(plane: &[u8], index: usize, bytes: usize) -> u32 {
    if bytes == 1 {
        u32::from(plane[index])
    } else {
        u32::from(u16::from_le_bytes([plane[index * 2], plane[index * 2 + 1]]))
    }
}

fn output(pixels: usize, channels: usize, bytes: usize) -> Result<Vec<u8>> {
    let size = pixels
        .checked_mul(channels * bytes)
        .filter(|&n| n <= MAX_BYTES)
        .ok_or(Error::Limit)?;
    zero(size)
}

impl Image {
    /// Preserve unsigned monochrome luma and synthesize neutral 4:2:0 chroma.
    pub fn mono_to_yuv420(&self) -> Result<Self> {
        self.validate_pixels()?;
        let [c] = self.layout.components.as_slice() else {
            return Err(CONVERSION);
        };
        if c.kind != kind::MONO
            || c.format != SampleFormat::Unsigned
            || !(8..=16).contains(&c.depth)
        {
            return Err(CONVERSION);
        }
        let mut out = Layout::yuv(c.depth, Sampling::Yuv420).blank(self.width, self.height)?;
        out.planes[0].copy_from_slice(&self.planes[0]);
        out.color = self.color;
        let neutral = (1u16 << (c.depth - 1)).to_le_bytes();
        for plane in &mut out.planes[1..] {
            for sample in plane.chunks_exact_mut(c.bytes()) {
                sample.copy_from_slice(&neutral[..c.bytes()]);
            }
        }
        Ok(out)
    }

    /// Bilinear reconstruction of an unsigned, unit-gain 2×2 Bayer mosaic.
    /// Average at the source precision before scaling to 8–16 bits. Returns
    /// tightly packed RGB, with two little-endian bytes per sample above 8 bits.
    pub fn demosaic_rgb(&self, depth: u16) -> Result<Vec<u8>> {
        self.validate_pixels()?;
        let [c] = self.layout.components.as_slice() else {
            return Err(CONVERSION);
        };
        let pattern = self.layout.pattern.as_ref().ok_or(CONVERSION)?;
        if c.kind != kind::FILTER_ARRAY
            || c.format != SampleFormat::Unsigned
            || !(8..=16).contains(&c.depth)
            || !(8..=16).contains(&depth)
            || (pattern.width, pattern.height) != (2, 2)
        {
            return Err(CONVERSION);
        }
        let mut sites = [0usize; 4];
        for (site, desc) in sites.iter_mut().zip(&pattern.sites) {
            if desc.gain_bits != 1.0f32.to_bits() || !(kind::RED..=kind::BLUE).contains(&desc.kind)
            {
                return Err(CONVERSION);
            }
            *site = usize::from(desc.kind - kind::RED);
        }
        if !matches!(
            sites,
            [0, 1, 1, 2] | [2, 1, 1, 0] | [1, 0, 2, 1] | [1, 2, 0, 1]
        ) {
            return Err(CONVERSION);
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let bytes = usize::from(depth.div_ceil(8));
        let src = &self.planes[0];
        let mut rgb = output(w * h, 3, bytes)?;
        for (index, pixel) in rgb.chunks_exact_mut(3 * bytes).enumerate() {
            let (x, y) = (index % w, index / w);
            let site = |x: usize, y: usize| sites[(y % 2) * 2 + x % 2];
            let native = site(x, y);
            let mut sums = [0; 3];
            let mut counts = [0; 3];
            for py in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for px in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let channel = site(px, py);
                    if channel != native || (x, y) == (px, py) {
                        sums[channel] += read(src, py * w + px, c.bytes());
                        counts[channel] += 1;
                    }
                }
            }
            for (i, dst) in pixel.chunks_exact_mut(bytes).enumerate() {
                let n = counts[i];
                let sample = (sums[i] + n / 2) / n.max(1);
                let scaled = if depth > c.depth {
                    (sample << (depth - c.depth)) | (sample >> (2 * c.depth - depth))
                } else {
                    sample >> (c.depth - depth)
                };
                dst.copy_from_slice(&scaled.to_le_bytes()[..bytes]);
            }
        }
        Ok(rgb)
    }

    fn rgba(&self, depth: u16) -> Result<[&[u8]; 4]> {
        self.validate_pixels()?;
        if self.planes.len() != 4 {
            return Err(CONVERSION);
        }
        let mut planes = [&[][..]; 4];
        for (plane, kind) in
            planes
                .iter_mut()
                .zip([kind::RED, kind::GREEN, kind::BLUE, kind::ALPHA])
        {
            let i = self
                .layout
                .components
                .iter()
                .position(|c| {
                    c.kind == kind && c.format == SampleFormat::Unsigned && c.depth == depth
                })
                .ok_or(CONVERSION)?;
            *plane = &self.planes[i];
        }
        Ok(planes)
    }

    /// Interleave straight RGBA with per-component precision reduction.
    pub fn to_rgba8(&self) -> Result<Vec<u8>> {
        let image = self.to_sdr8()?;
        let planes = image.rgba(8)?;
        let mut rgba = output(planes[0].len(), 4, 1)?;
        for (i, pixel) in rgba.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&planes.map(|p| p[i]));
        }
        Ok(rgba)
    }

    /// Composite straight RGBA in sample space after reducing each plane to 8 bits.
    pub fn composite_rgb8(&self, background: [u8; 3]) -> Result<Vec<u8>> {
        self.to_sdr8()?.composite(8, background.map(u32::from))
    }

    /// Composite four unsigned 16-bit planes to little-endian RGB16.
    /// Mixed component depths require explicit conversion first.
    pub fn composite_rgb16(&self, background: [u16; 3]) -> Result<Vec<u8>> {
        self.composite(16, background.map(u32::from))
    }

    fn composite(&self, depth: u16, bg: [u32; 3]) -> Result<Vec<u8>> {
        let planes = self.rgba(depth)?;
        let bytes = usize::from(depth / 8);
        let max = (1u32 << depth) - 1;
        let mut rgb = output(planes[0].len() / bytes, 3, bytes)?;
        for (i, pixel) in rgb.chunks_exact_mut(3 * bytes).enumerate() {
            let a = read(planes[3], i, bytes);
            for (j, out) in pixel.chunks_exact_mut(bytes).enumerate() {
                let value = (read(planes[j], i, bytes) * a + bg[j] * (max - a) + max / 2) / max;
                out.copy_from_slice(&value.to_le_bytes()[..bytes]);
            }
        }
        Ok(rgb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_chroma() {
        let mut mono = Layout::mono(10).blank(3, 3).unwrap();
        mono.planes[0][0] = 71;
        let image = mono.mono_to_yuv420().unwrap();
        assert_eq!(image.planes[0], mono.planes[0]);
        assert_eq!(image.planes[1], [0, 2].repeat(4));
        assert_eq!(image.planes[1], image.planes[2]);
        assert!(
            Layout::mono(64)
                .blank(4, 4)
                .unwrap()
                .mono_to_yuv420()
                .is_err()
        );
    }

    #[test]
    fn bayer_edges_and_bit_replication() {
        let mut layout = Layout::new(
            vec![Component::unsigned(kind::FILTER_ARRAY, 8)],
            Interleave::Component,
        );
        layout.pattern = Some(BayerPattern {
            width: 2,
            height: 2,
            sites: [4, 5, 5, 6]
                .into_iter()
                .map(|kind| Site {
                    kind,
                    gain_bits: 1f32.to_bits(),
                })
                .collect(),
        });
        let mut image = layout.blank(2, 2).unwrap();
        image.planes[0].copy_from_slice(&[255, 2, 5, 64]);
        let rgb = image.demosaic_rgb(8).unwrap();
        assert_eq!(rgb, [255, 4, 64, 255, 2, 64, 255, 5, 64, 255, 4, 64]);
        assert_eq!(
            &image.demosaic_rgb(10).unwrap()[..6],
            &[255, 3, 16, 0, 1, 1]
        );
        image.layout.pattern.as_mut().unwrap().sites[1].gain_bits = 0;
        assert!(image.demosaic_rgb(8).is_err());
    }

    #[test]
    fn straight_alpha_and_mixed_precision() {
        let mut image = Image::from_rgb8(
            3,
            1,
            true,
            12,
            &[1, 2, 3, 0, 60, 140, 220, 128, 9, 8, 7, 255],
        )
        .unwrap();
        assert_eq!(
            image.composite_rgb8([255; 3]).unwrap(),
            [255, 255, 255, 157, 197, 237, 9, 8, 7]
        );
        image.layout.components[2].depth = 16;
        image.planes[2] = vec![0, 3, 0, 220, 0, 7];
        assert_eq!(
            image.composite_rgb8([255; 3]).unwrap(),
            [255, 255, 255, 157, 197, 237, 9, 8, 7]
        );
        assert_eq!(image.composite_rgb16([0; 3]), Err(CONVERSION));
        let mut wide = Layout::rgb(16, true).blank(1, 1).unwrap();
        wide.planes[3] = vec![0, 128];
        assert_eq!(
            wide.composite_rgb16([65535; 3]).unwrap(),
            [255, 127, 255, 127, 255, 127]
        );
    }
}
