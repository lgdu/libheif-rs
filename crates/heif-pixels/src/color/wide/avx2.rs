// SPDX-License-Identifier: LGPL-3.0-or-later
use super::Format;
use std::arch::x86_64::*;

// Return the number of pixels written. The caller handles the scalar tail.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn blocks<const B: usize, const LE: bool>(
    dst: &mut [u8],
    [y, u, v]: [&[u8]; 3],
    fmt: Format,
    [r, gu, gv, b]: [f32; 4],
    full: bool,
) -> usize {
    let n = y.len() / 32 * 16;
    let mono = fmt.plane_count() == 1;
    let sub = fmt.chroma_divisor();
    assert!((B == 6 || B == 8) && dst.len() / B >= n);
    assert!(mono || (u.len() >= 2 * n / sub && v.len() >= 2 * n / sub));
    let scale = (1 << (fmt.bit_depth() - 8)) as f32;
    // SAFETY: the caller enabled AVX2. Each block reads 16 luma words and
    // either 8 or 16 words per chroma plane, entirely inside the checked
    // slices. Monochrome never accesses chroma. Stores cover 16 * B bytes.
    unsafe {
        let max = _mm256_set1_epi16((1 << fmt.bit_depth()) - 1);
        let color = |i: usize| {
            let load = |words| _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(words));
            let l = load(_mm_loadu_si128(y.as_ptr().add(i * 2).cast()));
            let l = if full {
                l
            } else {
                _mm256_mul_ps(
                    _mm256_sub_ps(l, _mm256_set1_ps(16. * scale)),
                    _mm256_set1_ps(1.1689),
                )
            };
            let chroma = |plane: &[u8]| {
                let ptr = plane.as_ptr().add(i * 2 / sub).cast();
                let words = if sub == 2 {
                    let four = _mm_loadl_epi64(ptr);
                    _mm_unpacklo_epi16(four, four)
                } else {
                    _mm_loadu_si128(ptr)
                };
                let c = _mm256_sub_ps(load(words), _mm256_set1_ps(128. * scale));
                if full {
                    c
                } else {
                    _mm256_mul_ps(c, _mm256_set1_ps(1.1429))
                }
            };
            let (cb, cr) = (chroma(u), chroma(v));
            let add = |base, k, c| _mm256_add_ps(base, _mm256_mul_ps(_mm256_set1_ps(k), c));
            let round = |c| _mm256_cvttps_epi32(_mm256_add_ps(c, _mm256_set1_ps(0.5)));
            [
                round(add(l, r, cr)),
                round(add(add(l, gu, cb), gv, cr)),
                round(add(l, b, cb)),
            ]
        };
        let endian = |a| {
            if LE {
                a
            } else {
                _mm256_or_si256(_mm256_slli_epi16::<8>(a), _mm256_srli_epi16::<8>(a))
            }
        };
        for x in (0..n).step_by(16) {
            let [red, green, blue] = if mono {
                [endian(_mm256_loadu_si256(y.as_ptr().add(2 * x).cast())); 3]
            } else {
                let (lo, hi) = (color(x), color(x + 8));
                let channel = |c: usize| {
                    let words = _mm256_min_epu16(_mm256_packus_epi32(lo[c], hi[c]), max);
                    endian(_mm256_permute4x64_epi64::<0xd8>(words))
                };
                [channel(0), channel(1), channel(2)]
            };
            let out = dst.as_mut_ptr().add(x * B);
            if B == 6 {
                super::super::avx2::store_rgb::<2>(out, red, green, blue);
            } else {
                let alpha = endian(max);
                let rg0 = _mm256_unpacklo_epi16(red, green);
                let rg1 = _mm256_unpackhi_epi16(red, green);
                let ba0 = _mm256_unpacklo_epi16(blue, alpha);
                let ba1 = _mm256_unpackhi_epi16(blue, alpha);
                for (j, (rg, ba)) in [(rg0, ba0), (rg1, ba1)].into_iter().enumerate() {
                    let a = _mm256_unpacklo_epi32(rg, ba);
                    let b = _mm256_unpackhi_epi32(rg, ba);
                    _mm256_storeu_si256(
                        out.add(j * 32).cast(),
                        _mm256_permute2x128_si256::<0x20>(a, b),
                    );
                    _mm256_storeu_si256(
                        out.add(64 + j * 32).cast(),
                        _mm256_permute2x128_si256::<0x31>(a, b),
                    );
                }
            }
        }
    }
    n
}
