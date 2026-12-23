// SPDX-License-Identifier: LGPL-3.0-or-later
use super::Strip;
use crate::hdr::avx2::{unpack, write_rgb};
use std::arch::x86_64::*;

impl Strip<'_> {
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn run<const S: usize>(&self, src: &[u8], dst: &mut [u8]) {
        // SAFETY: vector_row bounds the source, destination, both gain
        // windows and the vertical weights. The unpacked base and 1x gain
        // indices are bytes. Interpolated indices are at most 255*(2*S)^2.
        unsafe {
            let last = if S == 1 { 255 } else { 255 * 4 * S * S };
            assert!(self.curves.iter().all(|c| c.factor.len() > last));
            let lanes = if S == 2 {
                _mm_setr_epi8(0, 3, 0, 3, 3, 6, 3, 6, 6, 9, 6, 9, 9, 12, 9, 12)
            } else {
                _mm_setr_epi8(0, 3, 0, 3, 0, 3, 0, 3, 3, 6, 3, 6, 3, 6, 3, 6)
            };
            let wx = if S == 2 {
                _mm_set1_epi32(0x03010103)
            } else {
                _mm_setr_epi8(7, 1, 5, 3, 3, 5, 1, 7, 7, 1, 5, 3, 3, 5, 1, 7)
            };
            let wy0 = _mm_set1_epi16((2 * S - self.dy) as i16);
            let wy1 = _mm_set1_epi16(self.dy as i16);
            for (i, out) in dst.chunks_exact_mut(48).enumerate() {
                let p = if self.flip {
                    src.len() - 24 * (i + 1)
                } else {
                    24 * i
                };
                let rgb = unpack(src.as_ptr().add(p), self.flip);
                let at = 24 * i / S;
                let top = self.top.as_ptr().add(at);
                let idx = if S == 1 {
                    unpack(top, false)
                } else {
                    let a = _mm_loadu_si128(top.cast());
                    let b = _mm_loadu_si128(self.bottom.as_ptr().add(at).cast());
                    [0, 1, 2].map(|c| {
                        let offsets = _mm_add_epi8(lanes, _mm_set1_epi8(c));
                        let row = |v| _mm_maddubs_epi16(_mm_shuffle_epi8(v, offsets), wx);
                        let sum = _mm_add_epi16(
                            _mm_mullo_epi16(row(a), wy0),
                            _mm_mullo_epi16(row(b), wy1),
                        );
                        _mm256_cvtepu16_epi32(sum)
                    })
                };
                let linear = [0, 1, 2].map(|c| {
                    let curve = &self.curves[c];
                    let base = _mm256_i32gather_ps::<4>(curve.base.as_ptr(), rgb[c]);
                    let gain = _mm256_i32gather_ps::<4>(curve.factor.as_ptr(), idx[c]);
                    _mm256_add_ps(_mm256_mul_ps(base, gain), _mm256_set1_ps(curve.bias - 0.5))
                });
                write_rgb(self.matrix, linear, out);
            }
        }
    }
}
