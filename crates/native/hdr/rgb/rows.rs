// SPDX-License-Identifier: LGPL-3.0-or-later
//! A gain image is private to one composition. The grid writes each output
//! pixel exactly once, but neither tile nor scanline order is guaranteed.
use std::sync::Mutex;

const MIN_ROWS: usize = 64;

pub(in crate::hdr) struct Rows<'a> {
    bands: Vec<Band<'a>>,
    shared: &'a [u8],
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
        // Small fractional AVIF textures fit in one release band. Holding
        // that band's mutex while blending serializes all base tiles, and
        // discarding the whole texture on the last span saves no peak RSS.
        if cfg!(heif_av1) && scale == 0 && rgb.len() <= 256 * 1024 {
            return Self {
                bands: Vec::new(),
                shared: rgb,
                stride,
                band_height: height,
                height,
                scale,
                output_height,
            };
        }
        // Partition spans by the nearest gain row. A span can then touch
        // only the neighbouring band's first or last row. Invert the same
        // centre mapping to count the exact number of pixels per band.
        let edge = |n: usize| {
            (2 * n as u64 * output_height as u64)
                .saturating_sub(height as u64)
                .div_ceil(2 * height as u64) as usize
        };
        // Bound bookkeeping even on tall, narrow gain images.
        // A 1:1 map never borrows from the next band. Keep whole rows
        // together so every completed band can release all its pages.
        let direct = cfg!(heif_av1) && scale == 1;
        let band_height = if direct {
            16.max((64 * 1024) / stride)
        } else {
            MIN_ROWS.max((256 * 1024) / stride)
        };
        let bands = rgb
            .chunks_mut(band_height.saturating_mul(stride))
            .enumerate()
            .map(|(i, part)| {
                let start = i * band_height;
                let remaining = (edge(start + part.len() / stride) - edge(start)) * output_width;
                let border = if direct { 0 } else { stride };
                let (first, rest) = part.split_at_mut(border);
                let (rows, last) = rest.split_at_mut(rest.len().saturating_sub(border));
                Band {
                    first,
                    last,
                    body: Mutex::new(Body { rows, remaining }),
                }
            })
            .collect();
        Self {
            bands,
            shared: &[],
            stride,
            band_height,
            height,
            scale,
            output_height,
        }
    }

    pub(in crate::hdr) fn progressive(&self) -> bool {
        self.shared.is_empty()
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
        if !self.progressive() {
            let row = |i: usize| &self.shared[i * self.stride..(i + 1) * self.stride];
            return blend(row(top), row((top + 1).min(self.height - 1)), dy);
        }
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
        if band.first.is_empty() {
            let start = (y % rows) * self.stride;
            let a = &body.rows[start..start + self.stride];
            blend(a, a, 0);
        } else {
            blend(row(top), row((top + 1).min(self.height - 1)), dy);
        }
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
            // Only the private body is covered. Adjacent rows, live
            // allocation metadata and all other bands are excluded.
            unsafe {
                madvise(pages.as_mut_ptr().cast(), pages.len(), MADV_DONTNEED);
            }
        }
    }
}

#[cfg(all(test, heif_av1))]
#[test]
fn full_size_bands_release_only_after_the_last_span() {
    let (width, height) = (1024, 33);
    let stride = 6 * width;
    let mut data = vec![0; stride * height];
    for (i, row) in data.chunks_exact_mut(stride).enumerate() {
        row.fill((i + 1) as u8);
    }
    let rows = Rows::scaled(&mut data, stride, height, (width, height), 1);
    // The final band contains only one row. Finish it first and visit
    // all other rows twice, as when a grid splits each row across tiles.
    assert!(rows.bands.len() > 1);
    for count in [17, width - 17] {
        for y in (0..height).rev() {
            rows.with_pair(y, count, |a, b, dy| {
                assert_eq!(dy, 0);
                assert_eq!(a.len(), stride);
                assert!(a.iter().all(|&v| v == (y + 1) as u8));
                assert_eq!(a, b);
            });
        }
    }
    for band in &rows.bands {
        assert_eq!(band.body.lock().unwrap().remaining, 0);
    }
}

#[cfg(all(test, heif_av1))]
#[test]
fn small_fractional_maps_allow_concurrent_readers_at_both_edges() {
    let mut data = [1, 2, 3, 4, 5, 6];
    let rows = Rows::scaled(&mut data, 2, 3, (4, 5), 0);
    assert!(!rows.progressive());
    // Both tile jobs may use the same pair at once. This also exercises
    // centre projection and the replicated final row.
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                for (y, top, bottom, dy) in [(0, 1, 3, 0), (1, 1, 3, 4), (3, 3, 5, 6), (4, 5, 5, 0)]
                {
                    rows.with_pair(y, 2, |a, b, t| {
                        assert_eq!((a[0], b[0], t), (top, bottom, dy))
                    });
                }
            });
        }
    });
}
