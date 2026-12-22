// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{U, V, Y};
use std::arch::x86_64::*;

// Each shuffle places the samples belonging to one channel of one 16-byte
// source chunk in their final positions. The remaining lanes are zeroed.
const fn mask(channel: usize, chunk: usize) -> [i8; 16] {
    let mut bytes = [-1; 16];
    let mut i = 0;
    while i < 16 {
        let offset = 3 * i + channel;
        if offset / 16 == chunk {
            bytes[i] = (offset % 16) as i8;
        }
        i += 1;
    }
    bytes
}

#[target_feature(enable = "avx2")]
unsafe fn load<const BPP: usize>(rgb: *const u8) -> [__m128i; 3] {
    if BPP == 4 {
        // SAFETY: the caller supplies 16 complete RGBA pixels and AVX2.
        // Group each lane's four pixels by channel, then join its two
        // halves so that each u64 lane holds eight consecutive samples.
        unsafe {
            let half = |p: *const u8| {
                let pixels = _mm256_loadu_si256(p.cast());
                let mask = _mm_setr_epi8(0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15);
                let grouped = _mm256_shuffle_epi8(pixels, _mm256_broadcastsi128_si256(mask));
                _mm256_permutevar8x32_epi32(grouped, _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7))
            };
            let a = half(rgb);
            let b = half(rgb.add(32));
            let rb = _mm256_unpacklo_epi64(a, b);
            let ga = _mm256_unpackhi_epi64(a, b);
            return [
                _mm256_castsi256_si128(rb),
                _mm256_castsi256_si128(ga),
                _mm256_extracti128_si256::<1>(rb),
            ];
        }
    }
    // SAFETY: the caller supplies 48 readable bytes, loads are unaligned.
    let [a, b, c] = unsafe { [0, 16, 32].map(|i| _mm_loadu_si128(rgb.add(i).cast())) };
    // SAFETY: AVX2 is available and each shuffle mask has 16 bytes.
    let channel = |n| unsafe {
        // SAFETY: each mask is exactly 16 bytes. The indices are constant
        // after inlining the three calls below.
        let m = |i| _mm_loadu_si128(mask(n, i).as_ptr().cast());
        _mm_or_si128(
            _mm_shuffle_epi8(a, m(0)),
            _mm_or_si128(_mm_shuffle_epi8(b, m(1)), _mm_shuffle_epi8(c, m(2))),
        )
    };
    [channel(0), channel(1), channel(2)]
}

#[target_feature(enable = "avx2")]
#[allow(unused_unsafe)] // Arithmetic intrinsics require unsafe in Rust 1.85.
unsafe fn dot([r, g, b]: [__m256; 3], k: [f32; 3], bias: f32) -> __m128i {
    // SAFETY: runtime detection excludes CPUs without AVX2.
    unsafe {
        let mul = |v, c| _mm256_mul_ps(v, _mm256_set1_ps(c));
        let rg = _mm256_add_ps(mul(r, k[0]), mul(g, k[1]));
        let sum = _mm256_add_ps(rg, mul(b, k[2]));
        let shifted = _mm256_add_ps(sum, _mm256_set1_ps(bias));
        let rounded = _mm256_cvttps_epi32(_mm256_add_ps(shifted, _mm256_set1_ps(0.5)));
        _mm_packs_epi32(
            _mm256_castsi256_si128(rounded),
            _mm256_extracti128_si256::<1>(rounded),
        )
    }
}

#[target_feature(enable = "avx2")]
unsafe fn luma(rgb: [__m128i; 3]) -> __m128i {
    // SAFETY: this function and dot have the same feature requirement.
    unsafe {
        let expand = |v| _mm256_cvtepi32_ps(_mm256_cvtepu8_epi32(v));
        let first = dot(rgb.map(expand), Y, 0.);
        let last = dot(rgb.map(|v| expand(_mm_srli_si128::<8>(v))), Y, 0.);
        _mm_packus_epi16(first, last)
    }
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn rows<const BPP: usize>(
    a: &[u8],
    b: &[u8],
    top: &mut [u8],
    bottom: &mut [u8],
    cb: &mut [u8],
    cr: &mut [u8],
) -> usize {
    assert!(matches!(BPP, 3 | 4));
    let end = a.len() / (16 * BPP) * 16;
    assert!(b.len() >= end * BPP && top.len() >= end && bottom.len() >= end);
    assert!(cb.len() >= end / 2 && cr.len() >= end / 2);
    for x in (0..end).step_by(16) {
        // SAFETY: both inputs cover 16 complete RGB pixels at this offset.
        let (p, q) = unsafe {
            (
                load::<BPP>(a.as_ptr().add(BPP * x)),
                load::<BPP>(b.as_ptr().add(BPP * x)),
            )
        };
        // SAFETY: AVX2 was detected by the caller, and both inputs cover
        // every lane of the current block.
        let uv = unsafe {
            let avg = |i: usize| {
                let sum = |r| _mm_maddubs_epi16(r, _mm_set1_epi8(1));
                let pairs = _mm_add_epi16(sum(p[i]), sum(q[i]));
                _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(_mm_srli_epi16::<2>(pairs)))
            };
            let rgb = [avg(0), avg(1), avg(2)];
            _mm_packus_epi16(dot(rgb, U, 128.), dot(rgb, V, 128.))
        };
        // SAFETY: the two luma slices cover end pixels and the chroma
        // slices end/2 samples. All four destinations are disjoint.
        unsafe {
            _mm_storeu_si128(top.as_mut_ptr().add(x).cast(), luma(p));
            _mm_storeu_si128(bottom.as_mut_ptr().add(x).cast(), luma(q));
            _mm_storel_epi64(cb.as_mut_ptr().add(x / 2).cast(), uv);
            _mm_storel_epi64(cr.as_mut_ptr().add(x / 2).cast(), _mm_srli_si128::<8>(uv));
        }
    }
    end
}

/// Validate the unused bits of little-endian high-depth words.
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn valid_words<const MAX: u16>(data: &[u8]) -> bool {
    let mut chunks = data.chunks_exact(32);
    // SAFETY: AVX2 is enabled. All unaligned loads have 32 bytes available.
    unsafe {
        let mut mask = _mm256_setzero_si256();
        for chunk in &mut chunks {
            mask = _mm256_or_si256(mask, _mm256_loadu_si256(chunk.as_ptr().cast()));
        }
        _mm256_testz_si256(mask, _mm256_set1_epi16(!MAX as i16)) != 0
            && chunks
                .remainder()
                .chunks_exact(2)
                .all(|p| p[1] <= (MAX >> 8) as u8)
    }
}

#[target_feature(enable = "avx2")]
pub(crate) unsafe fn split<const BPP: usize>(
    rgb: &[u8],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
) -> usize {
    assert!(matches!(BPP, 3 | 4));
    let end = rgb.len() / (16 * BPP) * 16;
    assert!(r.len() >= end && g.len() >= end && b.len() >= end);
    for x in (0..end).step_by(16) {
        // SAFETY: each iteration reads exactly 16 RGB or RGBA pixels and writes
        // 16 bytes to each checked, non-overlapping channel.
        unsafe {
            let [red, green, blue] = load::<BPP>(rgb.as_ptr().add(BPP * x));
            _mm_storeu_si128(r.as_mut_ptr().add(x).cast(), red);
            _mm_storeu_si128(g.as_mut_ptr().add(x).cast(), green);
            _mm_storeu_si128(b.as_mut_ptr().add(x).cast(), blue);
        }
    }
    end
}

/// Append the last byte of each RGBA8 pixel in blocks of 32 pixels.
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn append_alpha(rgba: &[u8], alpha: &mut Vec<u8>) {
    let n = rgba.len() / 128 * 32;
    let out = alpha.spare_capacity_mut()[..n].as_mut_ptr();
    // SAFETY: each step reads 128 RGBA bytes and writes 32 distinct samples
    // in the checked spare capacity. All n bytes are initialized before set_len.
    unsafe {
        for x in (0..n).step_by(32) {
            let src = rgba.as_ptr().add(4 * x);
            let coverage = |i| _mm256_srli_epi32::<24>(_mm256_loadu_si256(src.add(i).cast()));
            let lo = _mm256_packus_epi32(coverage(0), coverage(32));
            let hi = _mm256_packus_epi32(coverage(64), coverage(96));
            // Packing acts on 128-bit lanes independently. Interleave their
            // four-byte groups to restore the source pixel order.
            let bytes = _mm256_packus_epi16(lo, hi);
            let order = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
            _mm256_storeu_si256(out.add(x).cast(), _mm256_permutevar8x32_epi32(bytes, order));
        }
        alpha.set_len(alpha.len() + n);
    }
}
