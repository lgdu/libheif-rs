// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{END, FIRST, HlgTable, LazyLock, ROOTS, START, UNIT};
use crate::hdr::avx2::{store_codes, unpack16};
use std::arch::x86_64::*;

// Two contiguous arrays give gather a fixed 8-byte stride independent
// of Rust tuple layout. The two arrays are shared across workers.
static COEFF: LazyLock<[Vec<f64>; 2]> = LazyLock::new(|| {
    [
        ROOTS.iter().map(|p| p.0).collect(),
        ROOTS.iter().map(|p| p.1).collect(),
    ]
});

#[target_feature(enable = "avx2")]
pub(super) unsafe fn render(table: &HlgTable, buf: &mut [u8], scale: f64) {
    let [inv, root] = &*COEFF;
    assert_eq!(table.bins.len(), END - START + 1);
    assert_eq!(inv.len(), 27 * 32);
    assert_eq!(root.len(), inv.len());
    // SAFETY: all gathers index arrays of the asserted lengths. Clamp
    // to a closed interval before extracting the high bits for each LUT.
    // Each load and store covers one complete 48-byte block.
    unsafe {
        let f = _mm256_set1_pd;
        let n = _mm256_set1_epi64x;
        let add = _mm256_add_pd;
        let mul = _mm256_mul_pd;
        let clamp = |v, lo, hi| _mm256_min_pd(_mm256_max_pd(v, f(lo)), f(hi));
        let four = |[r, g, b]: [__m128i; 3]| {
            let rgb = [r, g, b].map(|v| _mm256_cvtepi32_pd(v));
            let rg = add(mul(rgb[0], f(0.2627)), mul(rgb[1], f(0.678)));
            let y = mul(add(rg, mul(rgb[2], f(0.0593))), f(scale * 203. / 1000.));
            // Black can use any finite gain. Nonzero luminance is
            // already in [2^-26,1] for the selected headroom range.
            let y = clamp(y, f64::from_bits((FIRST as u64) << 47), 1.);
            let index = _mm256_sub_epi64(
                _mm256_srli_epi64::<47>(_mm256_castpd_si256(y)),
                n(FIRST as i64),
            );
            let t = add(
                mul(y, _mm256_i64gather_pd::<8>(inv.as_ptr(), index)),
                f(-1.),
            );
            let pair = |a, b| add(f(a), mul(t, f(b)));
            let a = pair(1., -1. / 6.);
            let b = pair(0.09722222222222222, -0.07021604938271607);
            let c = pair(0.05558770576131689, -0.04632308813443074);
            let d = pair(0.03988932589353759, -0.0351405966204974);
            let e = pair(0.031480117805862254, -0.02856529208309723);
            let t2 = mul(t, t);
            let t4 = mul(t2, t2);
            let v = add(
                add(a, mul(t2, b)),
                mul(t4, add(add(c, mul(t2, d)), mul(t4, e))),
            );
            let factor = mul(
                f(scale),
                mul(_mm256_i64gather_pd::<8>(root.as_ptr(), index), v),
            );
            rgb.map(|channel| {
                let x = clamp(
                    mul(channel, factor),
                    f64::from_bits((START as u64) << 43),
                    1.,
                );
                let bits = _mm256_castpd_si256(x);
                let k = _mm256_sub_epi64(_mm256_srli_epi64::<43>(bits), n(START as i64));
                let packed = _mm256_i64gather_epi64::<8>(table.bins.as_ptr().cast(), k);
                let off = _mm256_and_si256(bits, n((UNIT - 1) as i64));
                let edge = _mm256_and_si256(packed, n((UNIT * 2 - 1) as i64));
                let hi = _mm256_add_epi64(_mm256_srli_epi64::<44>(packed), n(1));
                let code = _mm256_add_epi64(hi, _mm256_cmpgt_epi64(edge, off));
                _mm256_castsi256_si128(_mm256_permutevar8x32_epi32(
                    code,
                    _mm256_setr_epi32(0, 2, 4, 6, 0, 0, 0, 0),
                ))
            })
        };
        for block in buf.chunks_exact_mut(48) {
            let rgb = unpack16(block);
            let lo = four(rgb.map(|c| _mm256_castsi256_si128(c)));
            let hi = four(rgb.map(|c| _mm256_extracti128_si256::<1>(c)));
            store_codes([0, 1, 2].map(|i| _mm256_set_m128i(hi[i], lo[i])), block);
        }
    }
}
