// SPDX-License-Identifier: LGPL-3.0-or-later
//! A gain image is private to one composition. The grid writes each output
//! pixel exactly once, but neither tile nor scanline order is guaranteed.
use std::sync::Mutex;

const MIN_ROWS: usize = 64;

pub(in crate::hdr) struct Rows<'a> {
    bands: Vec<Band<'a>>,
    stride: usize,
    band_height: usize,
    height: usize,
    scale: usize,
    output_height: usize,
}

struct Band<'a> {
    // Bilinear taps from adjacent bands can reach just these two rows.
    // Keep them until the whole image is done, even if this band finished.
    first: &'a [u8],
    last: &'a [u8],
    body: Mutex<Body<'a>>,
}

struct Body<'a> {
    rows: &'a mut [u8],
    remaining: usize,
}

impl<'a> Rows<'a> {
    pub(super) fn new(rgb: &'a mut [u8], width: usize, height: usize, scale: usize) -> Self {
        Self::scaled(
            rgb,
            3 * width,
            height,
            (width * scale, height * scale),
            scale,
        )
    }

    // A zero scale means the coordinates are in units of 1/(2*output_height).
    pub(in crate::hdr) fn scaled(
        rgb: &'a mut [u8],
        stride: usize,
        height: usize,
        (output_width, output_height): (usize, usize),
        scale: usize,
    ) -> Self {
        // Partition spans by the nearest gain row. A span can then touch
        // only the neighbouring band's first or last row. Invert the same
        // centre mapping to count the exact number of pixels per band.
        let edge = |n: usize| {
            (2 * n as u64 * output_height as u64)
                .saturating_sub(height as u64)
                .div_ceil(2 * height as u64) as usize
        };
        // Bound bookkeeping even on tall, narrow gain images.
        let band_height = MIN_ROWS.max((256 * 1024) / stride);
        let bands = rgb
            .chunks_mut(band_height.saturating_mul(stride))
            .enumerate()
            .map(|(i, part)| {
                let start = i * band_height;
                let remaining = (edge(start + part.len() / stride) - edge(start)) * output_width;
                let (first, rest) = part.split_at_mut(stride);
                let (rows, last) = rest.split_at_mut(rest.len().saturating_sub(stride));
                Band {
                    first,
                    last,
                    body: Mutex::new(Body { rows, remaining }),
                }
            })
            .collect();
        Self {
            bands,
            stride,
            band_height,
            height,
            scale,
            output_height,
        }
    }

    pub(in crate::hdr) fn with_pair(
        &self,
        y: usize,
        count: usize,
        blend: impl FnOnce(&[u8], &[u8], usize),
    ) {
        let s = self.scale;
        let rows = self.band_height;
        let (nearest, top, dy) = if s == 0 {
            let d = 2 * self.output_height as u64;
            let p = (2 * y as u64 + 1) * self.height as u64;
            let q = p.saturating_sub(d / 2).min((self.height - 1) as u64 * d);
            ((p / d) as usize, (q / d) as usize, (q % d) as usize)
        } else {
            let d = 2 * s;
            let q = (2 * y + 1).saturating_sub(s).min((self.height - 1) * d);
            (y / s, q / d, q % d)
        };
        let k = nearest / rows;
        let band = &self.bands[k];
        let mut body = band.body.lock().unwrap_or_else(|e| e.into_inner());
        let row = |i: usize| {
            let strip = &self.bands[i / rows];
            if i % rows == 0 {
                strip.first
            } else if i % rows == rows - 1 || i + 1 == self.height {
                strip.last
            } else {
                debug_assert_eq!(i / rows, k);
                let start = (i % rows - 1) * self.stride;
                &body.rows[start..start + self.stride]
            }
        };
        blend(row(top), row((top + 1).min(self.height - 1)), dy);
        body.remaining -= count;
        if body.remaining == 0 {
            discard(body.rows);
        }
    }
}

// Release physical pages as soon as all output spans using them have
// completed. The allocation stays intact. This is only a memory hint.
fn discard(_bytes: &mut [u8]) {
    #[cfg(all(
        feature = "prefault",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        use std::ffi::{c_int, c_void};
        unsafe extern "C" {
            fn madvise(addr: *mut c_void, length: usize, advice: c_int) -> c_int;
        }
        const MADV_DONTNEED: c_int = 4;
        if let Some(pages) = crate::grid::complete_pages(_bytes) {
            // SAFETY: these complete pages are exclusively borrowed
            // initialized u8 storage, never used for another pixel.
            // Only the band interior is covered. Adjacent rows, live
            // allocation metadata and all other bands are excluded.
            unsafe {
                madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_DONTNEED);
            }
        }
    }
}
