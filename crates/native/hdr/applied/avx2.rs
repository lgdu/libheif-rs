// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Applied, Column, Transform3};
use crate::hdr::avx2::{store_codes, unpack};
use std::arch::x86_64::*;

pub(super) struct Block {
    at: usize,
    taps: [u8; 16],
    weights: [u8; 16],
}

// One 16-byte window per component. Any span too wide for a shuffle
// or too near the right edge goes to the scalar implementation.
pub(super) fn blocks(columns: &[Column], dx: u64, stride: usize) -> Vec<Block> {
    let mut blocks = Vec::with_capacity(columns.len() / 8);
    for chunk in columns.chunks_exact(8) {
        let at = chunk[0].left;
        if at + 18 > stride || chunk[7].right > at + 15 {
            break;
        }
        let mut taps = [0; 16];
        let mut weights = [0; 16];
        for (i, c) in chunk.iter().enumerate() {
            taps[2 * i] = (c.left - at) as u8;
            taps[2 * i + 1] = (c.right - at) as u8;
            weights[2 * i] = (dx - c.frac) as u8;
            weights[2 * i + 1] = c.frac as u8;
        }
        blocks.push(Block { at, taps, weights });
    }
    blocks
}

// These helpers stay inside the AVX2 feature boundary even on rustc 1.85.
// Passing a closure to array::map can put the inner loop in a generic
// non-AVX function and emit out-of-line calls for individual intrinsics.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn codes(row: &[u8], at: usize, wide: bool) -> [__m256i; 3] {
    // SAFETY: the caller checks that eight complete pixels remain.
    unsafe {
        if wide {
            let mut codes = crate::hdr::avx2::unpack16(&row[6 * at..]);
            for c in &mut codes {
                *c = _mm256_and_si256(*c, _mm256_set1_epi32(1023));
            }
            codes
        } else {
            unpack(row.as_ptr().add(3 * at), false)
        }
    }
}

#[inline(always)]
unsafe fn transform(v: [__m256d; 3], matrix: &Transform3) -> [__m256d; 3] {
    // SAFETY: called only from the AVX2 kernel. Preserve the order of
    // the three scalar products; no contraction at the green channel.
    unsafe {
        let Some(rows) = matrix else { return v };
        let mut out = v;
        for (dst, &[r, g, b]) in out.iter_mut().zip(rows) {
            let red = _mm256_mul_pd(v[0], _mm256_set1_pd(r));
            let green = _mm256_mul_pd(v[1], _mm256_set1_pd(g));
            let blue = _mm256_mul_pd(v[2], _mm256_set1_pd(b));
            *dst = _mm256_add_pd(_mm256_add_pd(red, green), blue);
        }
        out
    }
}

impl<const N: usize> Applied<'_, N> {
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn four<const FRAC: bool, const HIGH: bool>(
        &self,
        rgb: [__m256i; 3],
        indices: [__m256i; 3],
        d: __m256d,
    ) -> [__m128i; 3] {
        // SAFETY: span validates the input and lookup table sizes.
        // codes masks 10-bit samples, and interpolation indices are
        // bounded by the weighted sum checked at the caller.
        unsafe {
            let p = &self.plan;
            let m = &p.metadata;
            let mut base = [_mm256_setzero_pd(); 3];
            for c in 0..3 {
                let idx = if HIGH {
                    _mm256_extracti128_si256::<1>(rgb[c])
                } else {
                    _mm256_castsi256_si128(rgb[c])
                };
                base[c] = _mm256_i32gather_pd::<8>(p.base[c].as_ptr(), idx);
            }
            if p.hlg {
                let r = _mm256_mul_pd(base[0], _mm256_set1_pd(0.2627));
                let g = _mm256_mul_pd(base[1], _mm256_set1_pd(0.678));
                let b = _mm256_mul_pd(base[2], _mm256_set1_pd(0.0593));
                let y = _mm256_add_pd(_mm256_add_pd(r, g), b);
                let mut lanes = [0.; 4];
                _mm256_storeu_pd(lanes.as_mut_ptr(), y);
                let gain = _mm256_loadu_pd(lanes.map(super::hlg_ootf).as_ptr());
                for v in &mut base {
                    *v = _mm256_mul_pd(*v, gain);
                }
            }
            let mut values = transform(base, &p.before);
            for c in 0..3 {
                let table = self.lut[c].as_ptr();
                let idx = if HIGH {
                    _mm256_extracti128_si256::<1>(indices[c])
                } else {
                    _mm256_castsi256_si128(indices[c])
                };
                // The fractional position is in [0,16320]. See Applied::gain.
                let gain = if FRAC {
                    let pos = _mm256_div_pd(_mm256_cvtepi32_pd(_mm_slli_epi32::<6>(idx)), d);
                    let j = _mm256_cvttpd_epi32(pos);
                    let t = _mm256_sub_pd(pos, _mm256_cvtepi32_pd(j));
                    let anchor = _mm256_i32gather_pd::<8>(table, j);
                    let r = _mm256_mul_pd(_mm256_set1_pd(self.log_step[c]), t);
                    let mut exp = _mm256_set1_pd(1. / 24.);
                    for a in [1. / 6., 0.5, 1., 1.] {
                        exp = _mm256_add_pd(_mm256_set1_pd(a), _mm256_mul_pd(r, exp));
                    }
                    _mm256_mul_pd(anchor, exp)
                } else {
                    _mm256_i32gather_pd::<8>(table, idx)
                };
                let v = _mm256_add_pd(values[c], _mm256_set1_pd(m.base_offset[c]));
                values[c] = _mm256_sub_pd(
                    _mm256_mul_pd(v, gain),
                    _mm256_set1_pd(m.alternate_offset[c]),
                );
            }
            let linear = transform(values, &p.after);
            let mut packed = [_mm_setzero_si128(); 3];
            for c in 0..3 {
                let z = _mm256_add_pd(
                    _mm256_mul_pd(linear[c], _mm256_set1_pd(self.quant)),
                    _mm256_set1_pd(0.5),
                );
                packed[c] = _mm256_cvttpd_epi32(_mm256_min_pd(z, _mm256_set1_pd(65535.)));
            }
            packed
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn avx2<const FRAC: bool>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        // SAFETY: span checks the CPU, slice lengths and dy. Each
        // horizontal sum is <=127*255, and each 32-bit weighted sum
        // is <=127*127*255. Only the table for the chosen scale is used.
        unsafe {
            let p = &self.plan;
            assert_eq!(N, 3);
            assert!(
                p.base
                    .iter()
                    .all(|t| t.len() == if p.depth == 10 { 1024 } else { 256 })
            );
            let d = _mm256_set1_pd((self.dx * self.dy) as f64);
            let wy = _mm256_set1_epi32(((dy as i32) << 16) | (self.dy as i32 - dy as i32));
            for (i, out) in dst.chunks_exact_mut(48).enumerate() {
                let rgb = codes(src, 8 * i, p.depth == 10);
                let indices = if self.scale == 1 {
                    codes(a, x + 8 * i, self.wide)
                } else {
                    let block = &self.blocks[x / 8 + i];
                    let offsets = _mm_loadu_si128(block.taps.as_ptr().cast());
                    let wx = _mm_loadu_si128(block.weights.as_ptr().cast());
                    let mut taps = [_mm256_setzero_si256(); 3];
                    for (c, tap) in taps.iter_mut().enumerate() {
                        let at = block.at + c;
                        let top = _mm_loadu_si128(a.as_ptr().add(at).cast());
                        let bottom = _mm_loadu_si128(b.as_ptr().add(at).cast());
                        let u = _mm_maddubs_epi16(_mm_shuffle_epi8(top, offsets), wx);
                        let v = _mm_maddubs_epi16(_mm_shuffle_epi8(bottom, offsets), wx);
                        let pairs =
                            _mm256_set_m128i(_mm_unpackhi_epi16(u, v), _mm_unpacklo_epi16(u, v));
                        *tap = _mm256_madd_epi16(pairs, wy);
                    }
                    taps
                };
                let lo = self.four::<FRAC, false>(rgb, indices, d);
                let hi = self.four::<FRAC, true>(rgb, indices, d);
                store_codes(
                    [
                        _mm256_set_m128i(hi[0], lo[0]),
                        _mm256_set_m128i(hi[1], lo[1]),
                        _mm256_set_m128i(hi[2], lo[2]),
                    ],
                    out,
                );
            }
        }
    }
}
