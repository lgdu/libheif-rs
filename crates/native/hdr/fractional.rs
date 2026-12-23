// SPDX-License-Identifier: LGPL-3.0-or-later
//! Eight exact pixel-centre interpolations at a time for a scalar gain map.
use super::Compositor;
use std::arch::x86_64::*;

pub(super) fn fill(c: &Compositor<'_>, x: usize, y: usize, out: &mut [f32]) -> usize {
    let (width, height) = c.size;
    let w = c.map.width as usize;
    // Signed 16-bit vertical weights, 32-bit horizontal phases. At least
    // two output pixels per input column keep all eight pairs in one window.
    if out.len() < 8
        || w < 8
        || w * 2 > width
        || width > i32::MAX as usize / 16
        || height > i16::MAX as usize / 2
        || !is_x86_feature_detected!("avx2")
    {
        return 0;
    }
    let h = c.map.height as usize;
    let (j, t) = super::coord(y, h, height);
    let k = (j + 1).min(h - 1);
    let a = &c.map.samples[j * w..(j + 1) * w];
    let b = &c.map.samples[k * w..(k + 1) * w];
    assert!(c.gain.len() >= 16321);
    // SAFETY: AVX2 checked above. Both rows have at least eight samples and
    // the gain table covers all clamped indices from 0 to 16320 inclusive.
    unsafe { avx2(c, x, a, b, t as i32, out) }
}

#[target_feature(enable = "avx2")]
unsafe fn avx2(c: &Compositor<'_>, x: usize, a: &[u8], b: &[u8], t: i32, out: &mut [f32]) -> usize {
    let w = a.len();
    let (width, height) = c.size;
    let dx = 2 * width;
    let dy = 2 * height;
    let q = ((2 * x + 1) * w) as i64 - width as i64;
    let first = q.div_euclid(dx as i64) as i32;
    let rem = q.rem_euclid(dx as i64) as i32;
    // SAFETY: AVX2, slice and LUT bounds are checked in fill. Width and
    // height limits keep all integer arithmetic within signed lane ranges.
    unsafe {
        let splat = _mm256_set1_epi32;
        let zero = _mm256_setzero_si256();
        let one = splat(1);
        let d = splat(dx as i32);
        let last = splat(dx as i32 - 1);
        let vertical = splat((dy as i32 - t) | (t << 16));
        let max = splat(16320);
        let mut col = splat(first);
        let mut u = _mm256_add_epi32(
            splat(rem),
            _mm256_mullo_epi32(
                _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7),
                splat(2 * w as i32),
            ),
        );
        // floor and remainder once for every lane. Seven advances of at
        // most half a column can cross at most four column boundaries.
        for _ in 0..4 {
            let carry = _mm256_cmpgt_epi32(u, last);
            col = _mm256_sub_epi32(col, carry);
            u = _mm256_sub_epi32(u, _mm256_and_si256(carry, d));
        }
        let columns = splat((16 * w / dx) as i32);
        let step = splat((16 * w % dx) as i32);
        let scale = _mm256_set1_pd(dx as f64);
        let denom = _mm256_set1_pd((dx * dy) as f64 / 64.);
        let interpolate = |l, r, u| {
            // All intermediate integers are exactly representable in f64.
            // Divide only after the bilinear sum; a rounded reciprocal can
            // move a final RGB16 channel across a rounding boundary.
            let l = _mm256_cvtepi32_pd(l);
            let delta = _mm256_sub_pd(_mm256_cvtepi32_pd(r), l);
            let sum = _mm256_add_pd(
                _mm256_mul_pd(l, scale),
                _mm256_mul_pd(delta, _mm256_cvtepi32_pd(u)),
            );
            let pos = _mm256_div_pd(sum, denom);
            let i = _mm256_cvttpd_epi32(pos);
            (
                i,
                _mm256_cvtpd_ps(_mm256_sub_pd(pos, _mm256_cvtepi32_pd(i))),
            )
        };
        for out in out.chunks_exact_mut(8) {
            let p = (_mm256_extract_epi32::<0>(col).max(0) as usize).min(w - 8);
            // Both unaligned loads stay entirely within their row.
            let top = _mm_loadl_epi64(a.as_ptr().add(p).cast());
            let bottom = _mm_loadl_epi64(b.as_ptr().add(p).cast());
            let pair = _mm256_cvtepu8_epi16(_mm_unpacklo_epi8(top, bottom));
            let row = _mm256_madd_epi16(pair, vertical);
            let id = _mm256_sub_epi32(col, splat(p as i32));
            let l = _mm256_permutevar8x32_epi32(row, _mm256_max_epi32(id, zero));
            let r = _mm256_permutevar8x32_epi32(
                row,
                _mm256_min_epi32(_mm256_add_epi32(id, one), splat(7)),
            );
            let (i0, f0) = interpolate(
                _mm256_castsi256_si128(l),
                _mm256_castsi256_si128(r),
                _mm256_castsi256_si128(u),
            );
            let (i1, f1) = interpolate(
                _mm256_extracti128_si256::<1>(l),
                _mm256_extracti128_si256::<1>(r),
                _mm256_extracti128_si256::<1>(u),
            );
            let index = _mm256_min_epi32(max, _mm256_max_epi32(zero, _mm256_set_m128i(i1, i0)));
            let next = _mm256_min_epi32(max, _mm256_add_epi32(index, one));
            let lo = _mm256_i32gather_ps::<4>(c.gain.as_ptr(), index);
            let hi = _mm256_i32gather_ps::<4>(c.gain.as_ptr(), next);
            let factor = _mm256_add_ps(
                lo,
                _mm256_mul_ps(_mm256_sub_ps(hi, lo), _mm256_set_m128(f1, f0)),
            );
            _mm256_storeu_ps(out.as_mut_ptr(), _mm256_min_ps(factor, hi));
            u = _mm256_add_epi32(u, step);
            let carry = _mm256_cmpgt_epi32(u, last);
            col = _mm256_add_epi32(col, _mm256_sub_epi32(columns, carry));
            u = _mm256_sub_epi32(u, _mm256_and_si256(carry, d));
        }
        out.len() / 8 * 8
    }
}
