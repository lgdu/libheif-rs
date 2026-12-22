// SPDX-License-Identifier: LGPL-3.0-or-later
use std::arch::x86_64::*;

// Each lane packs 16 RGB pixels into three consecutive 16-byte blocks.
// A negative shuffle index zeroes the positions filled by other channels.
const fn mask(block: usize, channel: usize) -> [i8; 32] {
    let mut bytes = [-1; 32];
    let mut i = 0;
    while i < 32 {
        let pos = 16 * block + i % 16;
        if pos % 3 == channel {
            bytes[i] = (pos / 3) as i8;
        }
        i += 1;
    }
    bytes
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn row(dst: &mut [u8], y: &[u8], u: &[u8], v: &[u8], coeff: [i32; 4]) {
    let n = y.len() / 32 * 32;
    assert_eq!(dst.len(), 3 * y.len());
    assert!(u.len() >= y.len().div_ceil(2) && v.len() >= y.len().div_ceil(2));
    let [r, gu, gv, b] = coeff;
    // SAFETY: the caller checks AVX2 support. Each iteration accesses 32
    // luma samples, 16 samples of each chroma channel and 96 output bytes.
    // All loads/stores are unaligned and stay inside the checked slices.
    unsafe {
        let center = _mm256_set1_epi16(128);
        let red = _mm256_set1_epi16(r as i16);
        let blue = _mm256_set1_epi16(b as i16);
        let green = _mm256_set1_epi32((gu & 0xffff) | (gv << 16));
        for x in (0..n).step_by(32) {
            let y8 = _mm256_loadu_si256(y.as_ptr().add(x).cast());
            let cb = _mm256_sub_epi16(
                _mm256_cvtepu8_epi16(_mm_loadu_si128(u.as_ptr().add(x / 2).cast())),
                center,
            );
            let cr = _mm256_sub_epi16(
                _mm256_cvtepu8_epi16(_mm_loadu_si128(v.as_ptr().add(x / 2).cast())),
                center,
            );

            // Rounded multiply-high with seven extra input bits is exactly
            // (chroma * coefficient + 128) >> 8. Green needs a 32-bit sum.
            let dr = _mm256_mulhrs_epi16(_mm256_slli_epi16::<7>(cr), red);
            let db = _mm256_mulhrs_epi16(_mm256_slli_epi16::<7>(cb), blue);
            let green_offset = |uv| {
                _mm256_srai_epi32::<8>(_mm256_add_epi32(
                    _mm256_madd_epi16(uv, green),
                    _mm256_set1_epi32(128),
                ))
            };
            let dg = _mm256_packs_epi32(
                green_offset(_mm256_unpacklo_epi16(cb, cr)),
                green_offset(_mm256_unpackhi_epi16(cb, cr)),
            );
            let lo = _mm256_unpacklo_epi8(y8, _mm256_setzero_si256());
            let hi = _mm256_unpackhi_epi8(y8, _mm256_setzero_si256());
            let channel = |d| {
                _mm256_packus_epi16(
                    _mm256_add_epi16(lo, _mm256_unpacklo_epi16(d, d)),
                    _mm256_add_epi16(hi, _mm256_unpackhi_epi16(d, d)),
                )
            };
            let (red, green, blue) = (channel(dr), channel(dg), channel(db));
            let pack = |i| {
                let shuffle =
                    |c, j| _mm256_shuffle_epi8(c, _mm256_loadu_si256(mask(i, j).as_ptr().cast()));
                _mm256_or_si256(
                    _mm256_or_si256(shuffle(red, 0), shuffle(green, 1)),
                    shuffle(blue, 2),
                )
            };
            let (a, b, c) = (pack(0), pack(1), pack(2));
            let out = dst.as_mut_ptr().add(3 * x);
            _mm256_storeu_si256(out.cast(), _mm256_permute2x128_si256::<0x20>(a, b));
            _mm256_storeu_si256(out.add(32).cast(), _mm256_permute2x128_si256::<0x30>(c, a));
            _mm256_storeu_si256(out.add(64).cast(), _mm256_permute2x128_si256::<0x31>(b, c));
        }
    }
    super::full_row(&mut dst[3 * n..], &y[n..], &u[n / 2..], &v[n / 2..], coeff);
}
