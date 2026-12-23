// SPDX-License-Identifier: LGPL-3.0-or-later
//! AArch64 linear-light ISO composition. NEON has no indexed gather,
//! so keep table lookups scalar and group arithmetic by colour channel.
use super::{Compositor, display::Matrix};
use std::arch::{aarch64::*, is_aarch64_feature_detected};

mod fractional;

/// Convert four linear pixels in channel order to interleaved RGB16LE.
/// The caller must enable NEON. All three channels are still unclipped.
#[inline]
#[target_feature(enable = "neon")]
pub(super) unsafe fn write_rgb(matrix: &Matrix, [r, g, b]: [float32x4_t; 3], dst: &mut [u8]) {
    assert!(dst.len() >= 24);
    // SAFETY: NEON is enabled. ST3 accepts unaligned addresses and writes
    // exactly three groups of four halfwords in pixel order.
    unsafe {
        let [r, g, b] = matrix.0.map(|[x, y, z]| {
            // Keep scalar rounding after each multiply and add. FCVTZU
            // clamps negatives to zero and UQXTN saturates at 65535.
            let rg = vaddq_f32(vmulq_n_f32(r, x), vmulq_n_f32(g, y));
            let rgb = vaddq_f32(rg, vmulq_n_f32(b, z));
            let code = vaddq_f32(rgb, vdupq_n_f32(0.5));
            let u = vqmovn_u32(vcvtq_u32_f32(code));
            #[cfg(target_endian = "big")]
            let u = vreinterpret_u16_u8(vrev16_u8(vreinterpret_u8_u16(u)));
            u
        });
        vst3_u16(dst.as_mut_ptr().cast(), uint16x4x3_t(r, g, b));
    }
}

impl Compositor<'_> {
    pub(super) fn matrix_row(
        &self,
        matrix: &Matrix,
        x: usize,
        y: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) -> bool {
        let (w, h) = (self.map.width as usize, self.map.height as usize);
        let half = self.size == (2 * w, 2 * h);
        if (!half && (self.size.0 == w || self.size.0 == 4 * w))
            || !is_aarch64_feature_detected!("neon")
        {
            return false;
        }
        let n = src.len() / 3;
        assert_eq!(dst.len(), 6 * n);
        let end = n & !7;
        // At most 1 KiB on each worker's stack, regardless of image size.
        const BLOCK: usize = 256;
        let mut values = [0.; BLOCK];
        for start in (0..end).step_by(BLOCK) {
            let len = BLOCK.min(end - start);
            let first = if flip { n - start - len } else { start };
            let factors = &mut values[..len];
            // SAFETY: NEON was checked above. Each factor block contains
            // complete groups of eight pixels, always in display order.
            unsafe {
                if half {
                    self.half_factors(x + start, y, factors);
                } else if !fractional::fill(self, x + start, y, factors) {
                    self.fractional_factors(x + start, y, factors);
                }
                self.transform(
                    matrix,
                    factors,
                    &src[3 * first..3 * (first + len)],
                    &mut dst[6 * start..6 * (start + len)],
                    flip,
                );
            }
        }
        if end < n {
            let first = if flip { 0 } else { end };
            self.compose_row::<false>(
                x + end,
                y,
                &src[3 * first..3 * (first + n - end)],
                &mut dst[6 * end..],
                flip,
            );
        }
        true
    }

    #[target_feature(enable = "neon")]
    unsafe fn half_factors(&self, x: usize, y: usize, out: &mut [f32]) {
        let w = self.map.width as usize;
        let h = self.map.height as usize;
        let j = y / 2;
        let k = if y % 2 == 0 {
            j.saturating_sub(1)
        } else {
            (j + 1).min(h - 1)
        };
        let a = &self.map.samples[j * w..(j + 1) * w];
        let b = &self.map.samples[k * w..(k + 1) * w];
        // For each pixel centre, keep both 3:1 weighted sums exact until
        // the 12-bit lookup. Odd strip starts need one extra sample.
        let (mid, adj) = if x % 2 == 0 {
            ([1, 1, 2, 2, 3, 3, 4, 4], [0, 2, 1, 3, 2, 4, 3, 5])
        } else {
            ([1, 2, 2, 3, 3, 4, 4, 5], [2, 1, 3, 2, 4, 3, 5, 4])
        };
        // SAFETY: NEON is enabled. Interior windows are eight samples
        // within each row. Each index array contains eight lanes.
        unsafe {
            let mid = vld1_u8(mid.as_ptr());
            let adj = vld1_u8(adj.as_ptr());
            for (i, block) in out.chunks_exact_mut(8).enumerate() {
                let p = x / 2 + 4 * i;
                if p > 0 && p + 7 <= w {
                    let top = vld1_u8(a.as_ptr().add(p - 1));
                    let bot = vld1_u8(b.as_ptr().add(p - 1));
                    let vertical = |idx| {
                        let t = vtbl1_u8(top, idx);
                        vaddw_u8(vmull_u8(t, vdup_n_u8(3)), vtbl1_u8(bot, idx))
                    };
                    let codes = vmlaq_n_u16(vertical(adj), vertical(mid), 3);
                    let mut indices = [0u16; 8];
                    vst1q_u16(indices.as_mut_ptr(), codes);
                    block.copy_from_slice(&indices.map(|idx| self.gain[usize::from(idx)]));
                } else {
                    let v = |i: usize| 3 * usize::from(a[i]) + usize::from(b[i]);
                    for (c, factor) in block.iter_mut().enumerate() {
                        let px = x + 8 * i + c;
                        let side = if px % 2 == 0 {
                            (px / 2).saturating_sub(1)
                        } else {
                            (px / 2 + 1).min(w - 1)
                        };
                        *factor = self.gain[3 * v(px / 2) + v(side)];
                    }
                }
            }
        }
    }

    #[target_feature(enable = "neon")]
    unsafe fn transform(
        &self,
        matrix: &Matrix,
        factors: &[f32],
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) {
        let offsets = if flip { [9, 6, 3, 0] } else { [0, 3, 6, 9] };
        // SAFETY: NEON is enabled. Loads use four f32 elements, the
        // destination has 24 bytes per group, table indices come from u8.
        unsafe {
            let bias = vdupq_n_f32(self.bias - 0.5);
            for (i, group) in factors.chunks_exact(4).enumerate() {
                let at = if flip {
                    src.len() - (i + 1) * 12
                } else {
                    i * 12
                };
                let input = &src[at..at + 12];
                let factor = vld1q_f32(group.as_ptr());
                let linear = [0, 1, 2].map(|c| {
                    let data = offsets.map(|p| self.rgb[usize::from(input[p + c])]);
                    vaddq_f32(vmulq_f32(vld1q_f32(data.as_ptr()), factor), bias)
                });
                write_rgb(matrix, linear, &mut dst[24 * i..24 * (i + 1)]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
