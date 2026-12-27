// SPDX-License-Identifier: LGPL-3.0-or-later
//! Mutable C planes. Each channel owns its allocation, so adding a channel
//! cannot invalidate pixel pointers previously returned for other channels.
use super::{Channel, Image, Plane, RGB, RGB8, RGBA8};
use crate::{
    ALLOCATION, Error, Failure, NULL, UNSUPPORTED, error, guarded,
    limits::{Limits, Reservation, writable_layout},
};
use std::{
    alloc::{Layout, alloc_zeroed},
    ptr,
};

const INVALID: Error = error(5, 2006, c"Invalid parameter value");
pub(super) const BAD_PLANE: Error = error(5, 0, c"Invalid image plane");
const CB: i32 = 1;
const CR: i32 = 2;
const ALPHA: i32 = 6;

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_create(
    width: i32,
    height: i32,
    colorspace: i32,
    chroma: i32,
    out: *mut *mut Image,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: the caller provides a writable, possibly uninitialized slot.
        unsafe { out.write(ptr::null_mut()) };
        // libheif 1.23 accepts the legacy monochrome alias for both
        // YCbCr and RGB. There is no storage until add_plane succeeds.
        let (colorspace, chroma) = match (colorspace, chroma) {
            (0, 0) => (2, 0),
            (RGB, 0) => (RGB, 3),
            pair @ ((0, 1..=3) | (RGB, 3 | 10..=15) | (2..=4, 0)) => pair,
            _ => return Err(INVALID),
        };
        let image = Box::new(Image {
            camera: None,
            components: Default::default(),
            extra: Default::default(),
            warnings: Vec::new(),
            profiles: Default::default(),
            _reservation: None,
            colorspace,
            chroma,
            width: width as u32,
            height: height as u32,
            chroma_location: None,
            premultiplied: false,
            channels: Vec::new(),
        });
        // SAFETY: transfer the image after complete initialization.
        unsafe { out.write(Box::into_raw(image)) };
        Ok(())
    })
}

pub(crate) fn subsampled(chroma: i32, channel: i32, w: u32, h: u32) -> (u32, u32) {
    match (channel, chroma) {
        (CB | CR, 1) => (w.div_ceil(2), h.div_ceil(2)),
        (CB | CR, 2) => (w.div_ceil(2), h),
        _ => (w, h),
    }
}

impl Channel {
    pub(super) fn allocate(
        mut plane: Plane,
        (stride, size, reservation): (i32, usize, Option<Reservation>),
    ) -> Result<Self, Error> {
        // Use the same lazy zeroing as calloc. A u8 allocation owns all
        // alignment slack so it can always be released as a Vec<u8>.
        let layout = Layout::array::<u8>(size).map_err(|_| Failure::Limit)?;
        // SAFETY: writable_layout returns at least one 64x64 plane.
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            return Err(ALLOCATION);
        }
        // SAFETY: the global allocator returned exactly size initialized
        // bytes with alignment 1, matching Vec<u8>'s allocation layout.
        plane.pixels = unsafe { Vec::from_raw_parts(ptr, size, size) };
        let offset = ptr.align_offset(16);
        let rounded = |x: u32| x.max(64).next_multiple_of(2);
        Ok(Self {
            physical: (rounded(plane.width), rounded(plane.height)),
            plane,
            stride,
            offset,
            _reservation: reservation,
        })
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_add_plane_safe(
    image: Option<&mut Image>,
    channel: i32,
    width: i32,
    height: i32,
    depth: i32,
    limits: *const Limits,
) -> Error {
    guarded(|| {
        let image = image.ok_or(NULL)?;
        let chroma = image.chroma;
        if channel == ALPHA && matches!(chroma, 10..=15) {
            return Err(BAD_PLANE);
        }
        let (w, h) = (width as u32, height as u32);
        if matches!(channel, CB | CR)
            && (w, h) != subsampled(chroma, channel, image.width, image.height)
        {
            return Err(INVALID);
        }
        let range = match (chroma, depth) {
            (RGB8, 24) | (RGBA8, 32) => 8,
            (RGB8 | RGBA8, n) if n != 8 => return Err(INVALID),
            (12..=15, n) if !(9..=16).contains(&n) => return Err(INVALID),
            (_, 1..=128) => depth,
            _ => return Err(BAD_PLANE),
        };
        if width == 0 || height == 0 {
            return Err(BAD_PLANE);
        }
        if width < 0 || height < 0 {
            return Err(Failure::Limit.into());
        }
        let components = match chroma {
            10 | 12 | 14 => 3,
            11 | 13 | 15 => 4,
            _ => 1,
        };
        let bytes = super::validation::sample_bytes(range) as u64 * components;
        // SAFETY: the caller retains the versioned limits prefix for this call.
        let layout = unsafe { writable_layout(w, h, bytes, limits) }?;
        let plane = Plane {
            channel,
            width: w,
            height: h,
            range,
            bits: (bytes * 8) as i32,
            pixels: Vec::new(),
        };
        image.channels.try_reserve(1).map_err(|_| ALLOCATION)?;
        image.channels.push(Channel::allocate(plane, layout)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_add_plane(
    image: Option<&mut Image>,
    channel: i32,
    width: i32,
    height: i32,
    depth: i32,
) -> Error {
    // SAFETY: the legacy interface has no limits table.
    unsafe { heif_image_add_plane_safe(image, channel, width, height, depth, ptr::null()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane(
    image: Option<&mut Image>,
    channel: i32,
    stride: *mut i32,
) -> *mut u8 {
    if stride.is_null() {
        return ptr::null_mut();
    }
    let plane = image.and_then(|i| {
        if let Some(c) = i.channels.iter_mut().find(|c| c.plane.channel == channel) {
            return Some((c.stride, c.plane.pixels.as_mut_ptr().wrapping_add(c.offset)));
        }
        let e = i
            .components
            .extra
            .iter_mut()
            .find(|e| e.is_plane(channel))?;
        Some((i32::try_from(e.stride).ok()?, e.bytes_mut().as_mut_ptr()))
    });
    let (step, data) = plane.unwrap_or((0, ptr::null_mut()));
    // SAFETY: the C caller supplies writable stride storage.
    unsafe { stride.write(step) };
    data
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_get_plane2(
    image: Option<&mut Image>,
    channel: i32,
    stride: *mut usize,
) -> *mut u8 {
    if stride.is_null() {
        return ptr::null_mut();
    }
    let mut n = 0;
    // SAFETY: use a temporary int and return the widened value through
    // caller-owned size_t storage.
    let p = unsafe { heif_image_get_plane(image, channel, &mut n) };
    // SAFETY: the caller supplies a writable size_t slot.
    unsafe { stride.write(n as usize) };
    p
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_premultiplied_alpha(image: Option<&mut Image>, flag: i32) {
    if let Some(i) = image {
        i.premultiplied = flag != 0;
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_set_chroma_location(image: Option<&mut Image>, location: u8) -> Error {
    guarded(|| {
        let i = image.ok_or(NULL)?;
        if location > 6 {
            return Err(INVALID);
        }
        i.chroma_location = Some(location);
        Ok(())
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_has_chroma_location(image: Option<&Image>) -> i32 {
    image.is_some_and(|i| i.chroma_location.is_some()).into()
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_get_chroma_location(image: Option<&Image>) -> u8 {
    image.and_then(|i| i.chroma_location).unwrap_or(0)
}

impl Channel {
    // Reserve replacement buffers before modifying any plane. Reuse existing
    // padding where possible, including previously extended padding.
    fn grow(&self, w: u32, h: u32) -> Result<Option<Self>, Error> {
        let p = &self.plane;
        if w < p.width || h < p.height {
            return Err(INVALID);
        }
        let bytes = (p.bits / 8) as u64;
        let stride = self.stride as usize;
        // Row alignment bytes are not usable padding. Growing past
        // 512 pixels may even reduce the stride (576 to 528 bytes).
        if w <= self.physical.0 && h <= self.physical.1 {
            return Ok(None);
        }
        // SAFETY: libheif's explicit resize interfaces take no limits.
        let layout = unsafe { writable_layout(w, h, bytes, ptr::null()) }?;
        let mut next = Self::allocate(
            Plane {
                channel: p.channel,
                width: w,
                height: h,
                bits: p.bits,
                range: p.range,
                pixels: Vec::new(),
            },
            layout,
        )?;
        next.plane.width = p.width;
        next.plane.height = p.height;
        let row = p.width as usize * bytes as usize;
        let src = p.pixels[self.offset..].chunks_exact(stride);
        let dest = next.plane.pixels[next.offset..].chunks_exact_mut(next.stride as usize);
        for (a, b) in src.zip(dest).take(p.height as usize) {
            b[..row].copy_from_slice(&a[..row]);
        }
        Ok(Some(next))
    }

    // Padding repeats the final sample and row, preserving visible geometry.
    // Visible growth fills with black (neutral 128 on 8-bit chroma planes).
    pub(super) fn fill(&mut self, w: u32, h: u32, padding: bool) {
        let p = &mut self.plane;
        let bytes = (p.bits / 8) as usize;
        let old = p.width as usize * bytes;
        let end = w as usize * bytes;
        let stride = self.stride as usize;
        let fill = if matches!(p.channel, CB | CR) && bytes == 1 {
            128
        } else {
            0
        };
        let pixels = &mut p.pixels[self.offset..];
        if old < end {
            for row in pixels.chunks_exact_mut(stride).take(p.height as usize) {
                if padding {
                    let (visible, right) = row[..end].split_at_mut(old);
                    for pixel in right.chunks_exact_mut(bytes) {
                        pixel.copy_from_slice(&visible[old - bytes..]);
                    }
                } else {
                    row[old..end].fill(fill);
                }
            }
        }
        let last = (p.height as usize - 1) * stride;
        for y in p.height as usize..h as usize {
            if padding {
                pixels.copy_within(last..last + end, y * stride);
            } else {
                pixels[y * stride..y * stride + end].fill(fill);
            }
        }
        if !padding {
            p.width = w;
            p.height = h;
        }
    }
}

impl Image {
    fn extend(&mut self, w: u32, h: u32, padding: bool) -> Result<(), Error> {
        if w < self.width || h < self.height {
            return Err(INVALID);
        }
        if !padding && (w, h) == (self.width, self.height) {
            return Ok(());
        }
        if w > i32::MAX as u32 || h > i32::MAX as u32 {
            return Err(Failure::Limit.into());
        }
        // In visible growth the no-shrink check takes precedence even
        // over an unsupported auxiliary plane layout.
        if !padding
            && self.channels.iter().any(|c| {
                let p = &c.plane;
                let (x, y) = subsampled(self.chroma, p.channel, w, h);
                x < p.width || y < p.height
            })
        {
            return Err(INVALID);
        }
        let mut plans = Vec::new();
        plans
            .try_reserve_exact(self.channels.len())
            .map_err(|_| ALLOCATION)?;
        for c in &self.channels {
            let p = &c.plane;
            if !matches!(p.channel, CB | CR) && (p.width, p.height) != (self.width, self.height) {
                return Err(UNSUPPORTED);
            }
            let (x, y) = subsampled(self.chroma, p.channel, w, h);
            plans.push((x, y, c.grow(x, y)?));
        }
        for (c, (x, y, next)) in self.channels.iter_mut().zip(plans) {
            if let Some(next) = next {
                *c = next;
            }
            c.fill(x, y, padding);
        }
        if !padding {
            if (w, h) != (self.width, self.height) {
                self.invalidate_capture();
            }
            self.width = w;
            self.height = h;
        }
        Ok(())
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_extend_padding_to_size(
    image: Option<&mut Image>,
    w: i32,
    h: i32,
) -> Error {
    guarded(|| {
        if w < 0 || h < 0 {
            return Err(INVALID);
        }
        image.ok_or(NULL)?.extend(w as u32, h as u32, true)
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_extend_to_size_fill_with_zero(
    image: Option<&mut Image>,
    w: u32,
    h: u32,
) -> Error {
    guarded(|| image.ok_or(NULL)?.extend(w, h, false))
}

#[cfg(test)]
mod contracts;
