// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Image, Output, Plane, writable::subsampled};
use crate::{Error, Failure, NULL, UNSUPPORTED, guarded};
use std::{ffi::c_void, ptr};

impl Image {
    /// Keep both alpha canvases charged during independent resampling.
    pub(crate) fn scale_mask(
        self,
        w: u32,
        h: u32,
        budget: &std::sync::Arc<crate::limits::Budget>,
    ) -> Result<Image, Error> {
        if (self.width, self.height) == (w, h) {
            return Ok(self);
        }
        budget.check_pixels(w, h)?;
        let limits = budget.snapshot();
        let hold = budget.retain_frame(
            self.channels
                .iter()
                .filter(|c| c.plane.channel != 65535)
                .map(|c| {
                    let p = &c.plane;
                    let (cw, ch) = subsampled(self.chroma, p.channel, w, h);
                    let bytes = u64::try_from(p.bits)
                        .map_err(|_| Failure::Limit)?
                        .div_ceil(8);
                    limits.plane_layout(cw, ch, bytes).map(|(_, size)| size)
                }),
        )?;
        let mut scaled = self.scale(w, h)?;
        scaled._reservation = Some(hold);
        Ok(scaled)
    }

    // The reference uses the luma scale ratio for every plane, including
    // subsampled planes of an odd-sized input. Copy whole pixels as bytes.
    pub(crate) fn scale(&self, w: u32, h: u32) -> Result<Image, Error> {
        if w == 0 || h == 0 || self.width == 0 || self.height == 0 {
            return Err(Failure::ImageSize.into());
        }
        // Every source channel must have one unambiguous geometry before
        // we derive its stride, even if repeated channels share the same size.
        self.check_conversion_layout()?;
        let mut planes = Vec::new();
        let mut remaining = 256usize << 20;
        for c in &self.channels {
            let p = &c.plane;
            if p.channel == 65535 {
                continue;
            }
            if (p.width, p.height) != subsampled(self.chroma, p.channel, self.width, self.height) {
                return Err(UNSUPPORTED);
            }
            let (width, height) = subsampled(self.chroma, p.channel, w, h);
            let step = (p.bits / 8) as usize;
            let len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(step))
                .ok_or(Failure::Limit)?;
            remaining = remaining.checked_sub(len).ok_or(Failure::Limit)?;
            let mut pixels = Vec::new();
            pixels.try_reserve_exact(len).map_err(|_| Failure::Memory)?;
            for y in 0..height {
                let sy = (u64::from(y) * u64::from(self.height) / u64::from(h)) as usize;
                let start = c.offset + sy * c.stride as usize;
                let row = p
                    .pixels
                    .get(start..start + p.width as usize * step)
                    .ok_or(Failure::Invalid)?;
                for x in 0..width {
                    let sx = (u64::from(x) * u64::from(self.width) / u64::from(w)) as usize * step;
                    pixels.extend_from_slice(row.get(sx..sx + step).ok_or(Failure::Invalid)?);
                }
            }
            planes.push(Plane {
                channel: p.channel,
                width,
                height,
                bits: p.bits,
                range: p.range,
                pixels,
            });
        }
        // Channel insertion order is not significant for the image size.
        let mut result = Image::new(Output {
            nclx: None,
            colorspace: self.colorspace,
            chroma: self.chroma,
            premultiplied: false,
            planes,
        })?;
        result.width = w;
        result.height = h;
        result.copy_capture(self, w == self.width && h == self.height);
        Ok(result)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_scale_image(
    input: Option<&Image>,
    out: *mut *mut Image,
    width: i32,
    height: i32,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller supplied one writable result slot.
        unsafe { out.write(ptr::null_mut()) };
        let size = |v: i32| u32::try_from(v).map_err(|_| Failure::Limit);
        let image = input.ok_or(NULL)?.scale(size(width)?, size(height)?)?;
        // SAFETY: transfer the new image only on success.
        unsafe { out.write(Box::into_raw(Box::new(image))) };
        Ok(())
    })
}
