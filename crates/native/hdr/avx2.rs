// SPDX-License-Identifier: LGPL-3.0-or-later
//! Fused linear-light conversion for scalar ISO gain maps. Keep the
//! scalar order of operations, including rounding after the matrix.
//! No FMA, approximate transfer function or intermediate 16-bit RGB.
use super::{Compositor, display::Matrix};
use std::arch::x86_64::*;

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
            || !is_x86_feature_detected!("avx2")
        {
            return false;
        }
        let n = src.len() / 3;
        assert_eq!(dst.len(), 6 * n);
        // Bound scratch independently of the source width. An incomplete
        // group uses the scalar compositor, including at a flipped edge.
        const BLOCK: usize = 256;
        let mut factors = [0f32; BLOCK];
        let end = n & !7;
        for i in (0..end).step_by(BLOCK) {
            let len = BLOCK.min(end - i);
            let first = if flip { n - i - len } else { i };
            let gains = &mut factors[..len];
            if half {
                // SAFETY: AVX2 was checked above. The half-size layout
                // uses a table of all 255*16+1 possible weighted sums.
                unsafe { self.half_factors(x + i, y, gains) };
            } else {
                self.fractional_factors(x + i, y, gains);
            }
            // SAFETY: AVX2 checked, slices contain exactly len whole
            // pixels and len is divisible by 8.
            unsafe {
                self.transform(
                    matrix,
                    gains,
                    &src[3 * first..3 * (first + len)],
                    &mut dst[6 * i..6 * (i + len)],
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

    #[target_feature(enable = "avx2")]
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
        assert!(self.gain.len() >= 4081);
        // Adjacent output pixels use 3:1 and 1:3 weights. Both passes
        // retain the exact integer numerator until the gain lookup.
        // SAFETY: AVX2 checked by matrix_row. Each vector load is
        // contained in its row, and lookup indices are in 0..=4080.
        unsafe {
            let pairs = if x % 2 == 0 {
                _mm_setr_epi8(1, 0, 1, 2, 2, 1, 2, 3, 3, 2, 3, 4, 4, 3, 4, 5)
            } else {
                _mm_setr_epi8(1, 2, 2, 1, 2, 3, 3, 2, 3, 4, 4, 3, 4, 5, 5, 4)
            };
            for (i, block) in out.chunks_exact_mut(8).enumerate() {
                let start = x / 2 + 4 * i;
                if start > 0 && start + 7 <= w {
                    let at = start - 1;
                    let row = |r: &[u8]| {
                        _mm_shuffle_epi8(_mm_loadl_epi64(r.as_ptr().add(at).cast()), pairs)
                    };
                    let v = _mm_add_epi16(
                        _mm_maddubs_epi16(row(a), _mm_set1_epi16(0x0309)),
                        _mm_maddubs_epi16(row(b), _mm_set1_epi16(0x0103)),
                    );
                    let idx = _mm256_cvtepu16_epi32(v);
                    _mm256_storeu_ps(
                        block.as_mut_ptr(),
                        _mm256_i32gather_ps::<4>(self.gain.as_ptr(), idx),
                    );
                } else {
                    let vert = |p: usize| usize::from(a[p]) * 3 + usize::from(b[p]);
                    for (c, v) in block.iter_mut().enumerate() {
                        let p = x + i * 8 + c;
                        let q = if p % 2 == 0 {
                            (p / 2).saturating_sub(1)
                        } else {
                            (p / 2 + 1).min(w - 1)
                        };
                        *v = self.gain[3 * vert(p / 2) + vert(q)];
                    }
                }
            }
        }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn transform(
        &self,
        matrix: &Matrix,
        factors: &[f32],
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) {
        // SAFETY: caller supplies one 24-byte RGB8 block and one 48-byte
        // RGB16 block for each eight factors. Both unaligned input loads
        // stay in the 24 bytes. The zero-extended u8 indices are valid
        // in the 256-entry linearization LUT. Stores cover exactly 48 bytes.
        unsafe {
            let bias = _mm256_set1_ps(self.bias - 0.5);
            for (i, scale) in factors.chunks_exact(8).enumerate() {
                let p = if flip {
                    src.len() - (i + 1) * 24
                } else {
                    i * 24
                };
                let s = src.as_ptr().add(p);
                let [r, g, b] = unpack(s, flip);
                let gain = _mm256_loadu_ps(scale.as_ptr());
                let linear = |index| {
                    let value = _mm256_i32gather_ps::<4>(self.rgb.as_ptr(), index);
                    _mm256_add_ps(_mm256_mul_ps(value, gain), bias)
                };
                write_rgb(
                    matrix,
                    [linear(r), linear(g), linear(b)],
                    &mut dst[48 * i..],
                );
            }
        }
    }
}

/// Caller supplies at least 24 readable bytes and checks AVX2.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn unpack(s: *const u8, flip: bool) -> [__m256i; 3] {
    // SAFETY: the loads cover [0..16] and [8..24].
    unsafe {
        let shift = if flip {
            _mm_setr_epi8(9, 6, 3, 0, 10, 7, 4, 1, 11, 8, 5, 2, -1, -1, -1, -1)
        } else {
            _mm_setr_epi8(0, 3, 6, 9, 1, 4, 7, 10, 2, 5, 8, 11, -1, -1, -1, -1)
        };
        let lo = _mm_loadu_si128(s.cast());
        let hi = _mm_srli_si128::<4>(_mm_loadu_si128(s.add(8).cast()));
        let (lo, hi) = if flip { (hi, lo) } else { (lo, hi) };
        let a = _mm_shuffle_epi8(lo, shift);
        let b = _mm_shuffle_epi8(hi, shift);
        let rg = _mm_unpacklo_epi32(a, b);

        [
            _mm256_cvtepu8_epi32(rg),
            _mm256_cvtepu8_epi32(_mm_srli_si128::<8>(rg)),
            _mm256_cvtepu8_epi32(_mm_unpackhi_epi32(a, b)),
        ]
    }
}

/// Apply the matrix in linear light. The caller checks AVX2.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn write_rgb(matrix: &Matrix, [r, g, b]: [__m256; 3], dst: &mut [u8]) {
    assert!(dst.len() >= 48);
    // SAFETY: two 16+8 byte stores cover exactly the first 48 bytes.
    unsafe {
        let mut codes = [_mm256_setzero_si256(); 3];
        for (code, [x, y, z]) in codes.iter_mut().zip(matrix.0) {
            let red = _mm256_mul_ps(r, _mm256_set1_ps(x));
            let green = _mm256_mul_ps(g, _mm256_set1_ps(y));
            let blue = _mm256_mul_ps(b, _mm256_set1_ps(z));
            let sum = _mm256_add_ps(_mm256_add_ps(red, green), blue);
            let rounded = _mm256_add_ps(sum, _mm256_set1_ps(0.5));
            *code = _mm256_cvttps_epi32(_mm256_min_ps(rounded, _mm256_set1_ps(65535.)));
        }
        store_codes(codes, dst);
    }
}

#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn store_codes([r, g, b]: [__m256i; 3], dst: &mut [u8]) {
    assert!(dst.len() >= 48);
    // SAFETY: each 128-bit lane stores exactly 24 RGB16 bytes.
    unsafe {
        let rg = _mm256_packus_epi32(r, g);
        let b = _mm256_packus_epi32(b, b);
        // Within each 128-bit lane form the first 16 bytes of
        // four RGB triplets, followed by the remaining 8 bytes.
        let mix = |x, y| {
            _mm256_or_si256(
                _mm256_shuffle_epi8(rg, _mm256_broadcastsi128_si256(x)),
                _mm256_shuffle_epi8(b, _mm256_broadcastsi128_si256(y)),
            )
        };
        let head = mix(
            _mm_setr_epi8(0, 1, 8, 9, -1, -1, 2, 3, 10, 11, -1, -1, 4, 5, 12, 13),
            _mm_setr_epi8(-1, -1, -1, -1, 0, 1, -1, -1, -1, -1, 2, 3, -1, -1, -1, -1),
        );
        let tail = mix(
            _mm_setr_epi8(-1, -1, 6, 7, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1),
            _mm_setr_epi8(4, 5, -1, -1, -1, -1, 6, 7, -1, -1, -1, -1, -1, -1, -1, -1),
        );
        let d = dst.as_mut_ptr();
        _mm_storeu_si128(d.cast(), _mm256_castsi256_si128(head));
        _mm_storel_epi64(d.add(16).cast(), _mm256_castsi256_si128(tail));
        _mm_storeu_si128(d.add(24).cast(), _mm256_extracti128_si256::<1>(head));
        _mm_storel_epi64(d.add(40).cast(), _mm256_extracti128_si256::<1>(tail));
    }
}

#[cfg(test)]
mod tests;

// Deinterleave exactly 48 bytes without reading across the end of a row.
// Each shuffle places only the words from its input chunk in the result.
const fn mask(c: usize, chunk: usize) -> [i8; 16] {
    let mut m = [-1; 16];
    let mut i = 0;
    while i < 16 {
        let pos = 6 * (i / 2) + 2 * c + i % 2;
        if pos / 16 == chunk {
            m[i] = (pos % 16) as i8;
        }
        i += 1;
    }
    m
}
const MASKS: [[[i8; 16]; 3]; 3] = [
    [mask(0, 0), mask(0, 1), mask(0, 2)],
    [mask(1, 0), mask(1, 1), mask(1, 2)],
    [mask(2, 0), mask(2, 1), mask(2, 2)],
];

#[inline]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn unpack16(src: &[u8]) -> [__m256i; 3] {
    assert!(src.len() >= 48);
    // SAFETY: all three loads and the shuffle masks are exactly 16 bytes.
    unsafe {
        let ptr = src.as_ptr();
        let a = _mm_loadu_si128(ptr.cast());
        let b = _mm_loadu_si128(ptr.add(16).cast());
        let c = _mm_loadu_si128(ptr.add(32).cast());
        let mut channels = [_mm256_setzero_si256(); 3];
        for (dst, m) in channels.iter_mut().zip(&MASKS) {
            let x = _mm_shuffle_epi8(a, _mm_loadu_si128(m[0].as_ptr().cast()));
            let y = _mm_shuffle_epi8(b, _mm_loadu_si128(m[1].as_ptr().cast()));
            let z = _mm_shuffle_epi8(c, _mm_loadu_si128(m[2].as_ptr().cast()));
            *dst = _mm256_cvtepu16_epi32(_mm_or_si128(_mm_or_si128(x, y), z));
        }
        channels
    }
}
