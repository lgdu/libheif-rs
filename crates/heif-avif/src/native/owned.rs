// SPDX-License-Identifier: LGPL-3.0-or-later
//! Use the two final vectors for the first decoded picture. Its aligned
//! luma fits in color and both chroma planes fit in the future alpha buffer.
//! Pack visible samples after close, then overwrite that buffer with alpha.
use super::{Av1Config, DecodeError, PrimaryItem, Timing, decode};
use crate::rgba::zeroed_storage;
use crate::{Format, PlanarImage, PlanarInfo};
use std::ffi::c_int;

const ALIGN: usize = 64;

#[repr(C)]
pub(crate) struct Target {
    planes: [*mut u8; 3],
    stride: [isize; 2],
    width: c_int,
    height: c_int,
    depth: c_int,
    used: c_int,
    callback_ns: u64,
    timed: c_int,
}

struct Storage {
    color: Vec<u8>,
    alpha: Vec<u8>,
    y: usize,
    u: usize,
    v: usize,
    stride: usize,
}

impl Storage {
    fn new(w: u32, h: u32, fmt: Format) -> Result<Option<Self>, DecodeError> {
        if cfg!(target_endian = "big")
            || !matches!(fmt, Format::I420p10 | Format::I420p12)
            // AV1 sequence dimensions use at most 16 bits per axis.
            // Bound padded products even on 32-bit hosts before rounding.
            || w > 65536
            || h > 65536
            || w % 128 != 0
            || h % 2 != 0
        {
            return Ok(None);
        }
        let color_len = PlanarInfo::required_bytes(w, h, fmt).ok_or(DecodeError::Limit)?;
        let alpha_len = w as usize * h as usize * 2;
        let (w, h) = (w as usize, h as usize);
        // Pad each plane independently to a multiple of 128 samples in
        // both directions. Include alignment slack and SIMD tail guards.
        let stride = (w / 2).next_multiple_of(128) * 2;
        let chroma = stride * (h / 2).next_multiple_of(128);
        if w * 2 * h.next_multiple_of(128) + 2 * ALIGN > color_len
            || 2 * chroma + 3 * ALIGN > alpha_len
        {
            return Ok(None);
        }
        let color = zeroed_storage(color_len).ok_or(DecodeError::Limit)?;
        let alpha = zeroed_storage(alpha_len).ok_or(DecodeError::Limit)?;
        let y = color.as_ptr().align_offset(ALIGN);
        let u = alpha.as_ptr().align_offset(ALIGN);
        let v = u + chroma + ALIGN;
        Ok(Some(Self {
            color,
            alpha,
            y,
            u,
            v,
            stride,
        }))
    }
}

pub(crate) fn color(
    packet: &[u8],
    item: &PrimaryItem<'_>,
    config: Av1Config,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<(PlanarImage, Option<Vec<u8>>), DecodeError> {
    let (width, height) = (item.width, item.height);
    let format = config.format;
    if threads == 1 {
        if let Some(mut s) = Storage::new(width, height, format)? {
            let w = width as usize;
            let h = height as usize;
            // The alignment offsets and per-plane extents were bounded
            // before allocating. Keep both vectors exclusively available to
            // dav1d through picture_unref and close, including on errors.
            let mut target = Target {
                planes: [
                    s.color.as_mut_ptr().wrapping_add(s.y),
                    s.alpha.as_mut_ptr().wrapping_add(s.u),
                    s.alpha.as_mut_ptr().wrapping_add(s.v),
                ],
                stride: [(w * 2) as isize, s.stride as isize],
                width: width as c_int,
                height: height as c_int,
                depth: format.bit_depth().into(),
                used: 0,
                callback_ns: 0,
                timed: timing.is_some().into(),
            };
            let result = decode(
                packet,
                item,
                config,
                threads,
                timing.as_deref_mut(),
                Some(&mut target),
                |picture| picture.color,
            );
            // A refused layout or a request for another surface means
            // retrying with dav1d's allocator after dropping both vectors.
            // Other errors (including invalid AV1 headers) propagate.
            if target.used >= 0 {
                let source_color = result?;
                let mut dst = 2 * w * h;
                s.color.copy_within(s.y..s.y + dst, 0);
                for start in [s.u, s.v] {
                    for row in 0..h / 2 {
                        let at = start + row * s.stride;
                        s.color[dst..dst + w].copy_from_slice(&s.alpha[at..at + w]);
                        dst += w;
                    }
                }
                return Ok((
                    PlanarImage {
                        width,
                        height,
                        source_color,
                        format,
                        bytes: s.color,
                    },
                    Some(s.alpha),
                ));
            }
        }
    }
    let image = decode(packet, item, config, threads, timing, None, |picture| {
        picture.view().to_planar()
    })??;
    Ok((image, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonmatching_sizes_and_layouts_use_the_default_allocator() {
        for (w, h, fmt) in [
            (640, 360, Format::I420),
            (640, 360, Format::I422p10),
            (640, 360, Format::I444p12),
            (641, 360, Format::I420p10),
            (640, 361, Format::I420p10),
            (128, 2, Format::I420p10),
            (1 << 26, 2, Format::I420p10),
        ] {
            assert!(Storage::new(w, h, fmt).unwrap().is_none());
        }
    }

    #[test]
    #[cfg(target_endian = "little")]
    fn each_surface_fits_with_alignment_and_tail_padding() {
        let s = Storage::new(640, 360, Format::I420p10).unwrap().unwrap();
        assert_eq!(s.color.len(), 691200);
        assert_eq!(s.alpha.len(), 460800);
        for (v, start, end, span) in [
            (&s.color, s.y, s.color.len(), 640 * 384 * 2),
            (&s.alpha, s.u, s.v, s.stride * 256),
            (&s.alpha, s.v, s.alpha.len(), s.stride * 256),
        ] {
            assert_eq!((v.as_ptr().addr() + start) % ALIGN, 0);
            assert!(start + span + ALIGN <= end);
        }
    }
}
