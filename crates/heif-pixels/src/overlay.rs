// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEIF overlay composition at the first input's precision. libheif 1.23.7
//! uses the planar RGB converter here, even for packed RGB8 output.
use crate::{
    CompositeMode, Format, Nclx, PixelError, PlanarImage, PlanarInfo, color, reserve_pixels,
};

type Result<T> = std::result::Result<T, PixelError>;

fn filled(
    size: (u32, u32),
    format: Format,
    profile: Nclx,
    channels: &[u16],
) -> Result<PlanarImage> {
    let (width, height) = size;
    let len = PlanarInfo::required_bytes(width, height, format).ok_or(PixelError::Limit)?;
    let mut bytes = reserve_pixels(len)?;
    bytes.resize(len, 0);
    for (plane, code) in bytes.chunks_exact_mut(len / channels.len()).zip(channels) {
        let value = code >> (16 - format.bit_depth());
        if format.bit_depth() == 8 {
            plane.fill(value as u8);
        } else {
            for sample in plane.chunks_exact_mut(2) {
                sample.copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    Ok(PlanarImage {
        width,
        height,
        format,
        source_color: profile,
        bytes,
    })
}

#[inline]
fn get(image: &PlanarImage, i: usize) -> u16 {
    let bytes = &image.bytes;
    if image.format.bit_depth() == 8 {
        u16::from(bytes[i])
    } else {
        u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])
    }
}

#[inline]
fn put(image: &mut PlanarImage, i: usize, value: u16) {
    if image.format.bit_depth() == 8 {
        image.bytes[i] = value as u8;
    } else {
        image.bytes[2 * i..][..2].copy_from_slice(&value.to_le_bytes());
    }
}

// Return a matching pair of intervals in the source and destination.
// Negative 32-bit offsets, including i32::MIN, are valid in iovl.
fn overlap(offset: i32, src: u32, dst: u32) -> Option<(usize, usize, usize)> {
    let d = i64::from(offset);
    let start = d.max(0);
    let end = (d + i64::from(src)).min(i64::from(dst));
    (start < end).then(|| ((start - d) as usize, start as usize, (end - start) as usize))
}

struct Layer<'a> {
    image: &'a PlanarImage,
    factors: [f32; 4],
    chroma_width: usize,
    chroma_len: usize,
}
impl<'a> Layer<'a> {
    fn new(image: &'a PlanarImage) -> Result<Self> {
        image.validate()?;
        let (cw, ch) = image.format.chroma_dimensions(image.width, image.height);
        let p = image.source_color;
        let factors = match (image.format.chroma_id(), p.matrix, p.primaries) {
            (0, _, _) | (_, 0, _) => [0.; 4],
            (_, 10, 9) => color::coefficients(9)?,
            (_, 12, 12) => color::from_luma(0.228_974_63, 0.079_286_896),
            _ => color::coefficients(p.matrix)?,
        };
        Ok(Self {
            image,
            factors,
            chroma_width: cw,
            chroma_len: cw * ch,
        })
    }

    // The compatibility converter treats the second and third GBR
    // channels as chroma when expanding limited-range codes. For colour
    // management, all three channels and monochrome use the luma range.
    fn normalized_rgb(&self, x: usize, y: usize) -> [f64; 3] {
        let src = self.image;
        let depth = src.format.bit_depth();
        let mono = src.format.plane_count() == 1;
        if !src.source_color.full_range && (mono || src.source_color.matrix == 0) {
            let i = y * src.width as usize + x;
            let n = src.width as usize * src.height as usize;
            let raw = if mono {
                [get(src, i); 3]
            } else {
                [get(src, i + n * 2), get(src, i), get(src, i + n)]
            };
            let scale = f64::from(1u16 << (depth - 8));
            return raw.map(|c| ((f64::from(c) / scale - 16.) / 219.).clamp(0., 1.));
        }
        let [g, b, r] = self.gbr(x, y);
        let max = f64::from((1u16 << depth) - 1);
        [r, g, b].map(|c| f64::from(c) / max)
    }

    // Convert only pixels that intersect the canvas. Keep full-precision
    // RGB through the blend, including when the final request is RGB8.
    fn gbr(&self, x: usize, y: usize) -> [u16; 3] {
        let img = self.image;
        let fmt = img.format;
        let w = img.width as usize;
        let l = get(img, y * w + x);
        if fmt.plane_count() == 1 {
            return [l; 3];
        }
        let pos = w * img.height as usize
            + (y / fmt.chroma_divisor_y()) * self.chroma_width
            + x / fmt.chroma_divisor();
        let (u, v) = (get(img, pos), get(img, pos + self.chroma_len));
        let max = (1u16 << fmt.bit_depth()) - 1;
        let scale = (1u16 << (fmt.bit_depth() - 8)) as f32;
        let quantize = |c: f32| ((c + 0.5) as u16).min(max);
        let full = img.source_color.full_range;
        let mut y = f32::from(l);
        if img.source_color.matrix == 0 {
            if full {
                return [l, u, v];
            }
            let offset = 16. * scale;
            return [
                (y - offset) * 1.1689,
                (f32::from(u) - offset) * 1.1429,
                (f32::from(v) - offset) * 1.1429,
            ]
            .map(quantize);
        }
        let mut cb = f32::from(u) - 128. * scale;
        let mut cr = f32::from(v) - 128. * scale;
        if !full {
            y = (y - 16. * scale) * 1.1689;
            cb *= 1.1429;
            cr *= 1.1429;
        }
        let [r, gu, gv, b] = self.factors;
        [y + gu * cb + gv * cr, y + b * cb, y + r * cr].map(quantize)
    }
}

fn validate_mask(src: &PlanarImage, mask: Option<&PlanarImage>) -> Result<()> {
    if let Some(m) = mask {
        m.validate()?;
        if m.format.plane_count() != 1 || (m.width, m.height) != (src.width, src.height) {
            return Err(PixelError::Layout);
        }
    }
    Ok(())
}

/// Work surface used by the HEIC and AVIF adapters. The colour channels
/// use the identity matrix (planar G, B, R). Only SourceOver keeps alpha.
#[doc(hidden)]
pub struct OverlayCanvas {
    color: PlanarImage,
    alpha: Option<PlanarImage>,
}

impl OverlayCanvas {
    pub fn new(
        size: (u32, u32),
        background: [u16; 4],
        depth: u8,
        mut profile: Nclx,
        mode: CompositeMode,
    ) -> Result<Self> {
        let (fmt, mask) = match depth {
            8 => (Format::I444, Format::I400),
            10 => (Format::I444p10, Format::I400p10),
            12 => (Format::I444p12, Format::I400p12),
            _ => return Err(PixelError::Layout),
        };
        profile.matrix = 0;
        profile.full_range = true;
        let [r, g, b, a] = background;
        let color = filled(size, fmt, profile, &[g, b, r])?;
        let alpha = match mode {
            CompositeMode::Libheif => None,
            CompositeMode::SourceOver => Some(filled(size, mask, profile, &[a])?),
        };
        Ok(Self { color, alpha })
    }

    /// Visit normalized source RGB codes, clipped to the
    /// destination. Return coverage separately at its original depth.
    /// This is the input to the adapters' linear-light compositor.
    pub fn visit_rgb(
        size: (u32, u32),
        src: &PlanarImage,
        mask: Option<&PlanarImage>,
        offset: (i32, i32),
        mut visit: impl FnMut(u32, u32, [f64; 3], f64),
    ) -> Result<()> {
        if src.source_color.matrix == 0 && matches!(src.format.chroma_id(), 1 | 2) {
            return Err(PixelError::Layout);
        }
        let layer = Layer::new(src)?;
        validate_mask(src, mask)?;
        let Some((sx, dx, w)) = overlap(offset.0, src.width, size.0) else {
            return Ok(());
        };
        let Some((sy, dy, h)) = overlap(offset.1, src.height, size.1) else {
            return Ok(());
        };
        let amax = mask.map_or(1., |m| f64::from((1u16 << m.format.bit_depth()) - 1));
        for y in 0..h {
            for x in 0..w {
                let a = mask.map_or(1., |m| {
                    f64::from(get(m, (sy + y) * m.width as usize + sx + x)) / amax
                });
                if a > 0. {
                    let rgb = layer.normalized_rgb(sx + x, sy + y);
                    visit((dx + x) as u32, (dy + y) as u32, rgb, a);
                }
            }
        }
        Ok(())
    }

    pub fn place(
        &mut self,
        src: &PlanarImage,
        mask: Option<&PlanarImage>,
        premultiplied: bool,
        offset: (i32, i32),
    ) -> Result<()> {
        let layer = Layer::new(src)?;
        let dst = &mut self.color;
        let depth = dst.format.bit_depth();
        if src.format.bit_depth() > depth || (premultiplied && mask.is_none()) {
            return Err(PixelError::Layout);
        }
        validate_mask(src, mask)?;
        let Some((sx, dx, w)) = overlap(offset.0, src.width, dst.width) else {
            return Ok(());
        };
        let Some((sy, dy, h)) = overlap(offset.1, src.height, dst.height) else {
            return Ok(());
        };
        let n = (dst.width * dst.height) as usize;
        let max = (1u64 << depth) - 1;
        // libheif first matches alpha to the source colour depth, then
        // widens all planes together. SourceOver keeps native coverage.
        let compatibility = self.alpha.is_none();
        let alpha_depth = if compatibility {
            depth
        } else {
            mask.map_or(depth, |m| m.format.bit_depth())
        };
        let amax = (1u64 << alpha_depth) - 1;
        for y in 0..h {
            for x in 0..w {
                let i = (dy + y) * dst.width as usize + dx + x;
                let a = mask.map_or(amax, |m| {
                    let code = get(m, (sy + y) * m.width as usize + sx + x);
                    if compatibility {
                        let local = m.format.rescale_alpha(code, src.format);
                        u64::from(src.format.rescale_alpha(local, dst.format))
                    } else {
                        u64::from(code)
                    }
                });
                if a == 0 {
                    continue;
                }
                let codes = layer.gbr(sx + x, sy + y);
                // A fully covered sample replaces both the colour and
                // the opacity. Avoid three divisions and destination reads.
                if a == amax {
                    for (plane, code) in codes.into_iter().enumerate() {
                        let value = src.format.rescale_alpha(code, dst.format);
                        put(dst, i + plane * n, value);
                    }
                    if let Some(alpha) = &mut self.alpha {
                        put(alpha, i, max as u16);
                    }
                    continue;
                }
                let old = self.alpha.as_ref().map_or(max, |d| u64::from(get(d, i)));
                let sw = a * max;
                let dw = old * (amax - a);
                let sum = sw + dw;
                for (plane, code) in codes.into_iter().enumerate() {
                    let pos = i + plane * n;
                    let s = u64::from(src.format.rescale_alpha(code, dst.format));
                    let d = u64::from(get(dst, pos));
                    let out = if self.alpha.is_some() {
                        // Return straight codes. Premultiplied colour already
                        // carries its coverage. Clamp overshoot before adding.
                        let foreground = if premultiplied {
                            (s * amax).min(sw) * max
                        } else {
                            s * sw
                        };
                        (foreground + d * dw + sum / 2) / sum
                    } else {
                        // The reference always multiplies by alpha, even on
                        // prem input. Its overlay division truncates.
                        (s * a + d * (amax - a)) / amax
                    };
                    put(dst, pos, out as u16);
                }
                if let Some(alpha) = &mut self.alpha {
                    put(alpha, i, ((sum + amax / 2) / amax) as u16);
                }
            }
        }
        Ok(())
    }

    pub fn finish(self) -> (PlanarImage, Option<PlanarImage>) {
        (self.color, self.alpha)
    }
}

#[cfg(test)]
mod tests;
