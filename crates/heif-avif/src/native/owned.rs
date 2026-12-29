// SPDX-License-Identifier: LGPL-3.0-or-later
//! Rust-owned AV1 surfaces for single-threaded tiles, alpha and HDR pictures.
//! For alpha, the first picture's aligned luma fits in color and both chroma
//! planes fit in the future alpha buffer. Pack visible samples after close,
//! then overwrite that buffer with alpha.
use super::{Av1Config, DecodeError, PrimaryItem, Timing, decode};
use crate::rgba::zeroed_storage;
use crate::{Format, PlanarImage, PlanarInfo};
use std::ffi::c_int;

const ALIGN: usize = 64;

// Only use this layout for a single untransformed HDR base. Its RGB16
// destination would otherwise be live alongside all three source planes.
// After the callback and close, no native reference remains. The owner
// can then retire complete rows of all three planes as the output grows.
pub(crate) struct Surface444 {
    bytes: Vec<u8>,
    starts: [usize; 3],
    pending: [usize; 3],
    stride: usize,
    line: usize,
    pub(crate) color: heif_core::Nclx,
}

impl heif_pixels::Planes for Surface444 {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let offset = self.starts[plane] + row * self.stride;
        &self.bytes[offset..offset + self.line]
    }
}

impl Surface444 {
    pub(crate) fn retire(&mut self, end: usize) {
        for (ptr, start) in self.pending.iter_mut().zip(self.starts) {
            // Carry an incomplete page across bands. Some arm64 kernels
            // use 64 KiB pages, larger than the entire working strip.
            let end = start + end * self.stride;
            if end - *ptr >= 16 * 1024 {
                *ptr += crate::grid::discard_pages(&mut self.bytes[*ptr..end]);
            }
        }
    }
}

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
    chroma: c_int,
}

pub(crate) fn hdr_surface(
    item: &PrimaryItem<'_>,
    timing: Option<&mut Timing>,
) -> Result<Option<Surface444>, DecodeError> {
    crate::with_packet(
        item,
        crate::DecoderBackend::Dav1d,
        |packet, item, config| {
            if !matches!(config.format, Format::I444 | Format::I444p10) {
                return Ok(None);
            }
            let (w, h) = (item.width as usize, item.height as usize);
            // Bound all padded products on 32-bit targets too.
            if !(128..=4096).contains(&w) || !(128..=4096).contains(&h) {
                return Ok(None);
            }
            let step = config.format.bytes_per_sample();
            let stride = w.next_multiple_of(128) * step;
            let region = stride * h.next_multiple_of(128) + ALIGN;
            let mut bytes = zeroed_storage(3 * region + ALIGN).ok_or(DecodeError::Limit)?;
            let ptr = bytes.as_mut_ptr();
            let start = ptr.align_offset(ALIGN);
            let starts = [start, start + region, start + 2 * region];
            let mut target = Target {
                planes: starts.map(|s| ptr.wrapping_add(s)),
                stride: [stride as isize; 2],
                width: item.width as c_int,
                height: item.height as c_int,
                depth: config.format.bit_depth().into(),
                used: 0,
                callback_ns: 0,
                timed: timing.is_some().into(),
                chroma: 444,
            };
            // Each plane is a separate padded 128x128 multiple with its
            // own SIMD guard. Only copy the validated colour signal out of
            // the live callback. All storage stays exclusive until close.
            let result = decode(packet, item, config, 1, timing, Some(&mut target), |pic| {
                pic.color
            });
            if target.used < 0 {
                // Additional pictures need independent surfaces. The
                // ordinary path retries only after all storage is dropped.
                return Ok(None);
            }
            Ok(Some(Surface444 {
                bytes,
                starts,
                pending: starts,
                stride,
                line: w * step,
                color: result?,
            }))
        },
    )
}

// Keep a single surface per grid worker for its entire batch. Repeatedly
// freeing similarly sized large pictures can leave them resident in malloc
// arenas, even after the last decoder has been closed.
pub(crate) fn tile<T>(
    surface: &mut Vec<u8>,
    item: &PrimaryItem<'_>,
    mut timing: Option<&mut Timing>,
    consume: impl Fn(&super::Planes<'_>) -> T,
) -> Result<T, DecodeError> {
    crate::with_packet(
        item,
        crate::DecoderBackend::Dav1d,
        |packet, item, config| {
            let (w, h) = (item.width as usize, item.height as usize);
            if config.format == Format::I420
                && (128..=8192).contains(&w)
                && (128..=8192).contains(&h)
                && w % 128 == 0
                && h % 2 == 0
                && w * h <= 16 << 20
            {
                // Each plane is rounded independently to 128 x 128 samples,
                // with one SIMD guard per plane and slack for the first alignment.
                let stride = (w / 2).next_multiple_of(128);
                let luma = w * h.next_multiple_of(128);
                let chroma = stride * (h / 2).next_multiple_of(128);
                let len = luma + 2 * chroma + 4 * ALIGN;
                if surface.len() != len {
                    *surface = zeroed_storage(len).ok_or(DecodeError::Limit)?;
                } else {
                    surface.fill(0);
                }
                let base = surface.as_mut_ptr();
                let y = base.align_offset(ALIGN);
                let u = y + luma + ALIGN;
                let v = u + chroma + ALIGN;
                let mut target = Target {
                    planes: [y, u, v].map(|offset| base.wrapping_add(offset)),
                    stride: [w as isize, stride as isize],
                    width: w as c_int,
                    height: h as c_int,
                    depth: 8,
                    used: 0,
                    callback_ns: 0,
                    timed: timing.is_some().into(),
                    chroma: 420,
                };
                let result = decode(
                    packet,
                    item,
                    config,
                    1,
                    timing.as_deref_mut(),
                    Some(&mut target),
                    |pic| consume(&pic),
                );
                if target.used >= 0 {
                    return result;
                }
                // Additional pictures (e.g. film grain) need independent storage.
                // The bridge did not visit a picture and has closed the decoder.
                *surface = Vec::new();
            }
            decode(packet, item, config, 1, timing, None, |pic| consume(&pic))
        },
    )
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
                chroma: 420,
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

    #[cfg(feature = "encode")]
    #[test]
    fn grid_worker_reuses_padded_planes_and_falls_back_for_unaligned_widths() {
        // Round both chroma dimensions up separately. Compare actual
        // addresses observed by the decoder callback on two successive jobs.
        for width in [384, 382] {
            let height = 130;
            let rgb = [175, 31, 244].repeat(width * height);
            let file = crate::encode(&rgb, width as u32, height as u32, 80).unwrap();
            let item = PrimaryItem::parse(&file).unwrap();
            let mut surface = Vec::new();
            let mut last = None;
            for _ in 0..2 {
                let planes = tile(&mut surface, &item, None, |pic| {
                    [0, 1, 2].map(|p| pic.view().row(p, 0).unwrap().as_ptr().addr())
                })
                .unwrap();
                if width == 382 {
                    assert!(surface.is_empty());
                    continue;
                }
                assert_eq!(*last.get_or_insert(planes), planes);
                let base = surface.as_ptr().addr();
                let [y, u, v] = planes;
                assert!(planes.iter().all(|p| p % ALIGN == 0));
                assert!(base <= y && y + width * 256 + ALIGN <= u);
                assert!(u + 256 * 128 + ALIGN <= v);
                assert!(v + 256 * 128 + ALIGN <= base + surface.len());
            }
        }
    }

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
