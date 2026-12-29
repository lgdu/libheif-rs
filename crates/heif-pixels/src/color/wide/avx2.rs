// SPDX-License-Identifier: LGPL-3.0-or-later
use super::Format;
use std::arch::x86_64::*;

// Keep the arithmetic in AVX2 functions. On the minimum Rust compiler
// a non-inlined closure can drop the enclosing target feature and turn each
// intrinsic into a separate call through an out-of-line shim.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn chroma(ptr: *const u8, sub: usize, full: bool, offset: f32) -> __m256 {
    // SAFETY: a block contains 8/sub adjacent words from this plane.
    unsafe {
        let words = if sub == 2 {
            let four = _mm_loadl_epi64(ptr.cast());
            _mm_unpacklo_epi16(four, four)
        } else {
            _mm_loadu_si128(ptr.cast())
        };
        let c = _mm256_sub_ps(
            _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(words)),
            _mm256_set1_ps(offset),
        );
        if full {
            c
        } else {
            _mm256_mul_ps(c, _mm256_set1_ps(1.1429))
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn color(
    [y, u, v]: [*const u8; 3],
    sub: usize,
    full: bool,
    scale: f32,
    [r, gu, gv, b]: [f32; 4],
) -> [__m256i; 3] {
    // SAFETY: blocks checks all three planes before the first load.
    unsafe {
        let luma = _mm_loadu_si128(y.cast());
        let mut l = _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(luma));
        if !full {
            l = _mm256_mul_ps(
                _mm256_sub_ps(l, _mm256_set1_ps(16. * scale)),
                _mm256_set1_ps(1.1689),
            );
        }
        let cb = chroma(u, sub, full, 128. * scale);
        let cr = chroma(v, sub, full, 128. * scale);
        let red = _mm256_add_ps(l, _mm256_mul_ps(_mm256_set1_ps(r), cr));
        let green = _mm256_add_ps(l, _mm256_mul_ps(_mm256_set1_ps(gu), cb));
        let green = _mm256_add_ps(green, _mm256_mul_ps(_mm256_set1_ps(gv), cr));
        let blue = _mm256_add_ps(l, _mm256_mul_ps(_mm256_set1_ps(b), cb));
        let bias = _mm256_set1_ps(0.5);
        [
            _mm256_cvttps_epi32(_mm256_add_ps(red, bias)),
            _mm256_cvttps_epi32(_mm256_add_ps(green, bias)),
            _mm256_cvttps_epi32(_mm256_add_ps(blue, bias)),
        ]
    }
}

// Return the number of pixels written. The caller handles the scalar tail.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn blocks<const B: usize, const LE: bool>(
    dst: &mut [u8],
    [y, u, v]: [&[u8]; 3],
    fmt: Format,
    coeffs: [f32; 4],
    full: bool,
    gbr: bool,
) -> usize {
    let n = y.len() / 32 * 16;
    let mono = fmt.plane_count() == 1;
    let sub = fmt.chroma_divisor();
    assert!((B == 6 || B == 8) && dst.len() / B >= n);
    assert!(mono || (u.len() >= 2 * n / sub && v.len() >= 2 * n / sub));
    assert!(!gbr || (full && !mono && sub == 1));
    let scale = (1 << (fmt.bit_depth() - 8)) as f32;
    // SAFETY: the caller enabled AVX2. Each block reads 16 luma words and
    // either 8 or 16 words per chroma plane, entirely inside the checked
    // slices. Monochrome never accesses chroma. Stores cover 16 * B bytes.
    unsafe {
        let max = _mm256_set1_epi16((1 << fmt.bit_depth()) - 1);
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
            } else if gbr {
                [
                    endian(_mm256_loadu_si256(v.as_ptr().add(2 * x).cast())),
                    endian(_mm256_loadu_si256(y.as_ptr().add(2 * x).cast())),
                    endian(_mm256_loadu_si256(u.as_ptr().add(2 * x).cast())),
                ]
            } else {
                let py = y.as_ptr().add(2 * x);
                let pu = u.as_ptr().add(2 * x / sub);
                let pv = v.as_ptr().add(2 * x / sub);
                let lo = color([py, pu, pv], sub, full, scale, coeffs);
                let hi = color(
                    [py.add(16), pu.add(16 / sub), pv.add(16 / sub)],
                    sub,
                    full,
                    scale,
                    coeffs,
                );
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
