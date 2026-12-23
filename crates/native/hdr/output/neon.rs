// SPDX-License-Identifier: LGPL-3.0-or-later
//! Eight interleaved RGB16 pixels per load. The two-lane floating-point
//! kernels preserve the scalar order of operations and half-code tests.
use super::{END, FIRST, HlgTable, ROOTS, START, UNIT};
use std::arch::{aarch64::*, is_aarch64_feature_detected};

pub(super) fn render(table: &HlgTable, buf: &mut [u8], scale: f64) {
    assert!(is_aarch64_feature_detected!("neon"));
    assert_eq!(buf.len() % 48, 0);
    assert!((1. / 65535. ..=4. / 65535.).contains(&scale));
    // SAFETY: NEON is available. The input consists of full RGB16 blocks.
    unsafe { blocks(table, buf, scale) }
}

#[target_feature(enable = "neon")]
unsafe fn blocks(table: &HlgTable, buf: &mut [u8], scale: f64) {
    let roots = ROOTS.as_slice();
    assert!(roots.len() > 1023 * 32 - FIRST);
    assert_eq!(table.bins.len(), END - START + 1);
    // SAFETY: the caller checked NEON. Each 48-byte block is first
    // loaded in full, then overwritten. LD3/ST3 accept unaligned spans.
    unsafe {
        let lower = vdupq_n_f64(f64::from_bits((START as u64) << 43));
        let upper = vdupq_n_f64(1.);
        let dark = vdupq_n_f64(f64::from_bits((FIRST as u64) << 47));
        let one = vdupq_n_f64(1.);
        let code = |value: float64x2_t| {
            let bits = vreinterpretq_u64_f64(vminq_f64(vmaxq_f64(value, lower), upper));
            let buckets = vsubq_u64(vshrq_n_u64::<43>(bits), vdupq_n_u64(START as u64));
            // SAFETY: the clamp bounds both indices to 0..=END-START.
            let a = vgetq_lane_u64::<0>(buckets) as usize;
            let b = vgetq_lane_u64::<1>(buckets) as usize;
            let packed =
                vld1q_u64([*table.bins.get_unchecked(a), *table.bins.get_unchecked(b)].as_ptr());
            let offset = vandq_u64(bits, vdupq_n_u64(UNIT - 1));
            let boundary = vandq_u64(packed, vdupq_n_u64(2 * UNIT - 1));
            // A comparison returning all ones increments the lower code.
            vsubq_u64(vshrq_n_u64::<44>(packed), vcgeq_u64(offset, boundary))
        };
        let pair = |samples: [uint32x2_t; 3]| {
            let [r, g, b] = samples.map(|v| vcvtq_f64_u64(vmovl_u32(v)));
            let rg = vaddq_f64(vmulq_n_f64(r, 0.2627), vmulq_n_f64(g, 0.678));
            let y = vmulq_n_f64(vaddq_f64(rg, vmulq_n_f64(b, 0.0593)), scale * 203. / 1000.);
            // Only black needs the lower clamp. It stays black when the
            // channels are multiplied by this finite factor.
            let y = vminq_f64(vmaxq_f64(y, dark), upper);
            let indices = vsubq_u64(
                vshrq_n_u64::<47>(vreinterpretq_u64_f64(y)),
                vdupq_n_u64(FIRST as u64),
            );
            // SAFETY: y is in [2^-26, 1], hence both indices address ROOTS.
            let a = roots.get_unchecked(vgetq_lane_u64::<0>(indices) as usize);
            let b0 = roots.get_unchecked(vgetq_lane_u64::<1>(indices) as usize);
            let inv = vld1q_f64([a.0, b0.0].as_ptr());
            let factor = vld1q_f64([a.1, b0.1].as_ptr());
            let t = vsubq_f64(vmulq_f64(y, inv), one);
            let term = |a, b| vsubq_f64(vdupq_n_f64(a), vmulq_n_f64(t, b));
            let a = vsubq_f64(one, vdivq_f64(t, vdupq_n_f64(6.)));
            let b1 = term(0.09722222222222222, 0.07021604938271607);
            let c = term(0.05558770576131689, 0.04632308813443074);
            let d = term(0.03988932589353759, 0.0351405966204974);
            let e = term(0.031480117805862254, 0.02856529208309723);
            let t2 = vmulq_f64(t, t);
            let t4 = vmulq_f64(t2, t2);
            let low = vaddq_f64(a, vmulq_f64(t2, b1));
            let high = vaddq_f64(vaddq_f64(c, vmulq_f64(t2, d)), vmulq_f64(t4, e));
            let poly = vaddq_f64(low, vmulq_f64(t4, high));
            let gain = vmulq_n_f64(vmulq_f64(factor, poly), scale);
            [r, g, b].map(|v| code(vmulq_f64(v, gain)))
        };
        let four = |samples: [uint16x4_t; 3]| {
            let u = samples.map(|v| vmovl_u16(v));
            let left = pair(u.map(|v| vget_low_u32(v)));
            let right = pair(u.map(|v| vget_high_u32(v)));
            [0, 1, 2].map(|c| vmovn_u32(vmovn_high_u64(vmovn_u64(left[c]), right[c])))
        };
        for block in buf.chunks_exact_mut(48) {
            let uint16x8x3_t(r, g, b) = vld3q_u16(block.as_ptr().cast());
            let lo = four([r, g, b].map(|v| vget_low_u16(v)));
            let hi = four([r, g, b].map(|v| vget_high_u16(v)));
            let [r, g, b] = [0, 1, 2].map(|c| vcombine_u16(lo[c], hi[c]));
            vst3q_u16(block.as_mut_ptr().cast(), uint16x8x3_t(r, g, b));
        }
    }
}
