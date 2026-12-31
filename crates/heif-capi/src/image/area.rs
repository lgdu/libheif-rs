// SPDX-License-Identifier: LGPL-3.0-or-later
//! 1.23.7 pixelimage.cc uses different chroma origins for crop and extract.
use super::{Channel, Image, Plane, writable::subsampled};
use crate::{
    Error, Failure, NULL, UNSUPPORTED, error, guarded,
    limits::{Budget, Limits, writable_layout},
};
use std::ptr;

const INVALID: Error = error(5, 2006, c"Invalid image region");

struct Region {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

// Same quarter-sample weights as heif_pixels::sampling, applied directly
// to a strided input and only to the requested columns of this row.
fn interpolate(c: &Channel, x: u32, y: u32, vertical: bool, to: &mut [u8]) -> Result<(), Error> {
    let step = (c.plane.bits / 8) as usize;
    if !matches!(step, 1 | 2) {
        return Err(UNSUPPORTED);
    }
    let indices = |at: u32, n: u32| {
        let i = at / 2;
        let j = if at & 1 == 0 {
            i.saturating_sub(1)
        } else {
            (i + 1).min(n - 1)
        };
        (i, j)
    };
    let (top, bottom) = if vertical {
        indices(y, c.plane.height)
    } else {
        (y, y)
    };
    let sample = |row: u32, col: u32| {
        let pos = c.offset + row as usize * c.stride as usize + col as usize * step;
        let p = &c.plane.pixels[pos..];
        if step == 1 {
            u32::from(p[0])
        } else {
            u32::from(u16::from_ne_bytes([p[0], p[1]]))
        }
    };
    let column = |i| 3 * sample(top, i) + sample(bottom, i);
    for (dx, dst) in to.chunks_exact_mut(step).enumerate() {
        let (near, far) = indices(x + dx as u32, c.plane.width);
        let value = ((3 * column(near) + column(far) + 8) / 16) as u16;
        if step == 1 {
            dst[0] = value as u8;
        } else {
            dst.copy_from_slice(&value.to_ne_bytes());
        }
    }
    Ok(())
}

impl Image {
    /// Return a full tile without changing any plane or padding owned by the
    /// caller. Chroma and alpha repeat their own final sample and scanline.
    pub(crate) fn padded_tile(
        &self,
        (w, h): (u32, u32),
        limits: &std::sync::Arc<Budget>,
    ) -> Result<Self, Error> {
        if w < self.width || h < self.height || !self.components.extra.is_empty() {
            return Err(UNSUPPORTED);
        }
        // SAFETY: the shared budget lives through the copy.
        let mut out =
            unsafe { self.region(Region { x: 0, y: 0, w, h }, false, limits.as_limits()) }?;
        for (src, dst) in self.channels.iter().zip(&mut out.channels) {
            let full = (dst.plane.width, dst.plane.height);
            (dst.plane.width, dst.plane.height) = (src.plane.width, src.plane.height);
            dst.fill(full.0, full.1, true);
            (dst.plane.width, dst.plane.height) = full;
        }
        Ok(out)
    }

    /// SAFETY: limits is null or points to a live versioned table.
    unsafe fn region(
        &self,
        rect: Region,
        crop: bool,
        limits: *const Limits,
    ) -> Result<Self, Error> {
        let Region { x, y, w, h } = rect;
        if x >= self.width || y >= self.height {
            return Err(INVALID);
        }
        if w == 0 || h == 0 {
            return Err(error(5, 0, c"Empty image plane"));
        }
        if w.max(h) > i32::MAX as u32 {
            return Err(Failure::Limit.into());
        }
        let convert = crop
            && match self.chroma {
                1 => (x | y) & 1 != 0,
                2 => x & 1 != 0,
                _ => false,
            };
        let chroma = if convert { 3 } else { self.chroma };
        let mut channels = Vec::with_capacity(self.channels.len());
        let mut remaining = 256usize << 20;
        for c in &self.channels {
            let p = &c.plane;
            if subsampled(self.chroma, p.channel, self.width, self.height) != (p.width, p.height) {
                return Err(UNSUPPORTED);
            }
            let (width, height) = subsampled(chroma, p.channel, w, h);
            let step = (p.bits / 8) as usize;
            // SAFETY: the caller keeps the supplied limits live during allocation.
            let layout = unsafe { writable_layout(width, height, step as u64, limits) }?;
            remaining = remaining.checked_sub(layout.1).ok_or(Failure::Limit)?;
            let mut out = Channel::allocate(
                Plane {
                    width,
                    height,
                    bits: p.bits,
                    range: p.range,
                    channel: p.channel,
                    pixels: Vec::new(),
                },
                layout,
            )?;
            let (sx, sy) = subsampled(self.chroma, p.channel, x, y);
            let expand = convert && matches!(p.channel, 1 | 2);
            // The reference allocates the clipped rectangle first, then
            // extends it. Odd chroma origins can leave a zero sample inside
            // that rectangle, distinct from the 128 padding outside it.
            let (cw, ch) = subsampled(
                chroma,
                p.channel,
                w.min(self.width - x),
                h.min(self.height - y),
            );
            let bytes = cw.min(p.width - sx) as usize * step;
            for dy in 0..height {
                let at = out.offset + dy as usize * out.stride as usize;
                let to = &mut out.plane.pixels[at..at + width as usize * step];
                if expand {
                    interpolate(c, x, y + dy, self.chroma == 1, to)?;
                    continue;
                }
                if step == 1 && matches!(p.channel, 1 | 2) {
                    let from = if dy < ch { cw as usize } else { 0 };
                    to[from..].fill(128);
                }
                if dy < ch.min(p.height - sy) {
                    let start =
                        c.offset + (sy + dy) as usize * c.stride as usize + sx as usize * step;
                    to[..bytes].copy_from_slice(&p.pixels[start..start + bytes]);
                }
            }
            channels.push(out);
        }
        // SAFETY: caller keeps the limits live for both plane families.
        let mut out = unsafe { self.clone_at_size((w, h), channels, chroma, remaining, limits) }?;
        if !crop {
            out.warnings.clear();
        }
        let rect = heif_core::GridTransform::Crop {
            left: x,
            top: y,
            width: w,
            height: h,
        };
        let t = heif_core::uncompressed::RasterTransform::new((self.width, self.height), &[rect]);
        out.copy_component_area(self, (x, y), t.ok())?;
        Ok(out)
    }

    /// Clone the complete description, keeping independently allocated
    /// components separate even when they represent the same channel.
    /// SAFETY: limits is null or points to a live versioned table.
    pub(super) unsafe fn clone_at_size(
        &self,
        (w, h): (u32, u32),
        channels: Vec<Channel>,
        chroma: i32,
        mut remaining: usize,
        limits: *const Limits,
    ) -> Result<Self, Error> {
        let mut out = Self {
            camera: None,
            components: Default::default(),
            extra: self.extra.clone(),
            width: w,
            height: h,
            channels,
            chroma,
            colorspace: self.colorspace,
            chroma_location: self.chroma_location,
            profiles: self.profiles.clone(),
            warnings: self.warnings.clone(),
            premultiplied: self.premultiplied,
            _reservation: None,
        };
        // Independently allocated components use power-of-two sample slots.
        // Keep IDs stable even when planes and Bayer references were interleaved.
        for extra in &self.components.extra {
            let mut info = extra.info;
            let mut reservation = None;
            let step = (info.bits as usize).div_ceil(8).next_power_of_two();
            if extra.stride > 0 {
                if (info.width, info.height) != (self.width, self.height) {
                    return Err(UNSUPPORTED);
                }
                (info.width, info.height) = (w, h);
                // SAFETY: same versioned limits as the regular planes above.
                let (_, size, hold) = unsafe { writable_layout(w, h, step as u64, limits) }?;
                remaining = remaining.checked_sub(size).ok_or(Failure::Limit)?;
                reservation = hold;
            }
            out.add_extra(info)?;
            let dst = out.components.extra.last_mut().ok_or(INVALID)?;
            dst.id = extra.id;
            dst.uri = extra.uri.clone();
            dst._reservation = reservation;
        }
        out.components.monochrome = self.components.monochrome;
        out.components.content = self.components.content.clone();
        out.components.pattern = self.components.pattern.clone();
        out.copy_capture(self, true);
        Ok(out)
    }

    pub(super) fn copy_component_area(
        &mut self,
        source: &Image,
        (x, y): (u32, u32),
        transform: Option<heif_core::uncompressed::RasterTransform>,
    ) -> Result<(), Error> {
        let (w, h) = (self.width, self.height);
        for (extra, dst) in source
            .components
            .extra
            .iter()
            .zip(&mut self.components.extra)
        {
            if extra.stride > 0 {
                let step = (extra.info.bits as usize).div_ceil(8).next_power_of_two();
                if let Some(t) = transform
                    .filter(|t| t.swaps_axes() || t.original(0, 0) != (i64::from(x), i64::from(y)))
                {
                    for v in 0..h {
                        for u in 0..w {
                            let (sx, sy) = t.original(u, v);
                            let at = sy as usize * extra.stride + sx as usize * step;
                            let out = v as usize * dst.stride + u as usize * step;
                            dst.bytes_mut()[out..out + step]
                                .copy_from_slice(&extra.bytes()[at..at + step]);
                        }
                    }
                    continue;
                }
                let n = w.min(source.width - x) as usize * step;
                let stride = dst.stride;
                for (dy, row) in dst
                    .bytes_mut()
                    .chunks_exact_mut(stride)
                    .take(h.min(source.height - y) as usize)
                    .enumerate()
                {
                    let at = (y as usize + dy) * extra.stride + x as usize * step;
                    row[..n].copy_from_slice(&extra.bytes()[at..at + n]);
                }
            }
        }
        if let Some(p) = &source.components.pattern {
            let (w, h, sites) = transform
                .ok_or(INVALID)?
                .pattern(p.w, p.h, &p.sites)
                .map_err(Failure::from)?;
            self.components.pattern = Some(super::components::Pattern { w, h, sites });
        }
        if let Some(t) = transform {
            self.transform_capture(t);
        } else {
            self.invalidate_capture();
        }
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn heif_image_crop(
    image: Option<&mut Image>,
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
) -> Error {
    guarded(|| {
        let image = image.ok_or(NULL)?;
        let keep = |size: u32, a: i32, b: i32| {
            let margin = u32::try_from(a).ok()?.checked_add(u32::try_from(b).ok()?)?;
            size.checked_sub(margin).filter(|&n| n > 0)
        };
        let w = keep(image.width, left, right).ok_or(INVALID)?;
        let h = keep(image.height, top, bottom).ok_or(INVALID)?;
        // SAFETY: crop has no external limits table. Commit after all planes succeed.
        *image = unsafe {
            image.region(
                Region {
                    x: left as u32,
                    y: top as u32,
                    w,
                    h,
                },
                true,
                ptr::null(),
            )
        }?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn heif_image_extract_area(
    src: Option<&Image>,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    limits: *const Limits,
    out: *mut *mut Image,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: the caller provides a live limits prefix or null, and a
        // separate writable slot. The result owns every plane and profile.
        unsafe {
            let image = src
                .ok_or(NULL)?
                .region(Region { x, y, w, h }, false, limits)?;
            out.write(Box::into_raw(Box::new(image)));
        }
        Ok(())
    })
}

#[cfg(test)]
mod capture_tests {
    use super::*;
    use heif_core::uncompressed::{BayerPattern, Component, Interleave, Layout, Site, kind};

    #[test]
    fn private_and_bayer_crop_survives_native_slots() {
        let mut private = Component::unsigned(0x8001, 24);
        private.uri = Some("urn:test:raw".into());
        let mut layout = Layout::new(
            vec![private, Component::unsigned(kind::FILTER_ARRAY, 12)],
            Interleave::Component,
        );
        layout.pattern = Some(BayerPattern {
            width: 2,
            height: 2,
            sites: [kind::RED, kind::GREEN, kind::GREEN, kind::BLUE]
                .into_iter()
                .map(|kind| Site {
                    kind,
                    gain_bits: 1f32.to_bits(),
                })
                .collect(),
        });
        let mut source = layout.blank(4, 4).unwrap();
        for (i, v) in source.planes[0].iter_mut().enumerate() {
            *v = i as u8;
        }
        let mut native = super::super::unci::from_raw(source.clone(), 99, 99)
            .map_err(|e| e.code)
            .unwrap();
        assert_eq!(heif_image_crop(Some(&mut native), 1, 1, 1, 1).code, 0);
        let back = super::super::unci::convert(&native)
            .map_err(|e| e.code)
            .unwrap();
        let crop = heif_core::GridTransform::Crop {
            left: 1,
            top: 1,
            width: 2,
            height: 2,
        };
        let t = heif_core::uncompressed::RasterTransform::new((4, 4), &[crop]).unwrap();
        assert_eq!(back, source.into_display(t).unwrap());
    }
}
