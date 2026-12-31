// SPDX-License-Identifier: LGPL-3.0-or-later
//! Four RGB samples per integer filter, two per linear-light transform.
//! Preserve the scalar rounding points, including the division for a
//! fractional gain position. Do not contract multiplies and additions.
use super::{Applied, Transform3};
use std::arch::aarch64::*;

#[inline]
#[target_feature(enable = "neon")]
unsafe fn gains<const FRAC: bool>(
    lut: &[f64],
    sum: uint32x2_t,
    den: f64,
    log_step: f64,
) -> float64x2_t {
    // SAFETY: span checks the exact index range. In the fractional
    // case the clamped weighted sum gives positions 0..=16320.
    unsafe {
        if !FRAC {
            let lo = vget_lane_u32::<0>(sum) as usize;
            let hi = vget_lane_u32::<1>(sum) as usize;
            return vld1q_f64([*lut.get_unchecked(lo), *lut.get_unchecked(hi)].as_ptr());
        }
        let n = vcvtq_f64_u64(vmovl_u32(sum));
        let pos = vdivq_f64(vmulq_n_f64(n, 64.), vdupq_n_f64(den));
        let index = vcvtq_u64_f64(pos);
        let t = vsubq_f64(pos, vcvtq_f64_u64(index));
        let lo = vgetq_lane_u64::<0>(index) as usize;
        let hi = vgetq_lane_u64::<1>(index) as usize;
        let anchor = vld1q_f64([*lut.get_unchecked(lo), *lut.get_unchecked(hi)].as_ptr());
        let r = vmulq_n_f64(t, log_step);
        let mut exp = vdupq_n_f64(1. / 24.);
        for a in [1. / 6., 0.5, 1., 1.] {
            exp = vaddq_f64(vdupq_n_f64(a), vmulq_f64(r, exp));
        }
        vmulq_f64(anchor, exp)
    }
}

impl<const N: usize> Applied<'_, N> {
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn neon<const FRAC: bool>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        assert_eq!(N, 3);
        // Keep the horizontal weights in bytes. For both supported ratios
        // the reduced denominators agree on the two axes.
        if self.dx > 255 || self.dy > 255 || a.len() < 16 {
            return self.blend::<FRAC>(x, src, dst, false, (a, b, dy));
        }
        assert_eq!(a.len(), b.len());
        let p = &self.plan;
        let m = &p.metadata;
        let den = (self.dx * self.dy) as f64;
        let wy = dy as u16;
        let step = p.step();
        // SAFETY: use only full four-pixel blocks. Both row loads start
        // at most row.len()-16. Adjacent projected positions advance at
        // most one texel; four consecutive pixels need at most 5*3 bytes.
        // The caller selected nonempty LUTs and an unflipped span.
        unsafe {
            let convert = |[r, g, b]: [float64x2_t; 3], matrix: &Transform3| match matrix {
                None => [r, g, b],
                Some(rows) => rows.map(|[x, y, z]| {
                    let rg = vaddq_f64(vmulq_n_f64(r, x), vmulq_n_f64(g, y));
                    vaddq_f64(rg, vmulq_n_f64(b, z))
                }),
            };
            // For even 2:1 spans, four adjacent RGB pixels always use
            // three adjacent map samples. Only the two edges clamp.
            let fixed = !FRAC && self.scale == 2 && x % 2 == 0;
            let half_taps = vld1_u8([0, 3, 3, 6, 3, 6, 6, 9].as_ptr());
            let half_weights = vld1_u8([1, 3, 1, 3, 3, 1, 3, 1].as_ptr());
            let wide = p.depth == 10;
            assert!(
                p.base
                    .iter()
                    .all(|t| t.len() == if wide { 1024 } else { 256 })
            );
            // Triplet loads consume exactly four pixels. Mask to
            // ten bits before addressing the 1024-entry transfer table.
            let codes = |pixels: &[u8], wide: bool| {
                if wide {
                    let uint16x4x3_t(r, g, b) = vld3_u16(pixels.as_ptr().cast());
                    [r, g, b].map(|v| vand_u16(v, vdup_n_u16(1023)))
                } else {
                    [0, 1, 2].map(|c| {
                        vld1_u16(
                            [
                                pixels[c] as u16,
                                pixels[c + 3] as u16,
                                pixels[c + 6] as u16,
                                pixels[c + 9] as u16,
                            ]
                            .as_ptr(),
                        )
                    })
                }
            };
            for (block, (pixels, out)) in src
                .chunks_exact(4 * step)
                .zip(dst.chunks_exact_mut(24))
                .enumerate()
            {
                let sums = if self.scale == 1 {
                    let at = (x + block * 4) * if self.wide { 6 } else { 3 };
                    codes(&a[at..], self.wide).map(|s| vmovl_u16(s))
                } else {
                    let start = x + 4 * block;
                    let group = &self.columns[start..start + 4];
                    let tap = group[0].left;
                    let interior = fixed && (x != 0 || block != 0) && tap <= a.len() - 16;
                    let (start, indices, wx) = if interior {
                        (tap, half_taps, half_weights)
                    } else {
                        let start = group[0].left.min(a.len() - 16);
                        let taps = std::array::from_fn::<_, 8, _>(|i| {
                            let c = group[i % 4];
                            let offset = if i < 4 { c.left } else { c.right };
                            (offset - start) as u8
                        });
                        let weights = std::array::from_fn::<_, 8, _>(|i| {
                            let right = group[i % 4].frac;
                            (if i < 4 { self.dx - right } else { right }) as u8
                        });
                        (start, vld1_u8(taps.as_ptr()), vld1_u8(weights.as_ptr()))
                    };
                    let top = vld1q_u8(a.as_ptr().add(start));
                    let bottom = vld1q_u8(b.as_ptr().add(start));
                    [0, 1, 2].map(|c| {
                        let index = vadd_u8(indices, vdup_n_u8(c));
                        let row = |v| {
                            let pair = vmull_u8(vqtbl1_u8(v, index), wx);
                            vadd_u16(vget_low_u16(pair), vget_high_u16(pair))
                        };
                        // Horizontal sums are at most 255², vertical at most 255³.
                        let t = vmull_n_u16(row(top), self.dy as u16 - wy);
                        vmlal_n_u16(t, row(bottom), wy)
                    })
                };
                let codes = codes(pixels, wide);
                let pair = |high: bool, sums: [uint32x2_t; 3]| {
                    let mut base = [0, 1, 2].map(|c| {
                        let v = codes[c];
                        let (i, j) = if high {
                            (vget_lane_u16::<2>(v), vget_lane_u16::<3>(v))
                        } else {
                            (vget_lane_u16::<0>(v), vget_lane_u16::<1>(v))
                        };
                        let a = *p.base[c].get_unchecked(i as usize);
                        let b = *p.base[c].get_unchecked(j as usize);
                        vld1q_f64([a, b].as_ptr())
                    });
                    if p.hlg {
                        let rg =
                            vaddq_f64(vmulq_n_f64(base[0], 0.2627), vmulq_n_f64(base[1], 0.678));
                        let y = vaddq_f64(rg, vmulq_n_f64(base[2], 0.0593));
                        let gain = vld1q_f64(
                            [
                                super::hlg_ootf(vgetq_lane_f64::<0>(y)),
                                super::hlg_ootf(vgetq_lane_f64::<1>(y)),
                            ]
                            .as_ptr(),
                        );
                        base = base.map(|v| vmulq_f64(v, gain));
                    }
                    let input = convert(base, &p.before);
                    let scaled = [0, 1, 2].map(|c| {
                        let f = gains::<FRAC>(&self.lut[c], sums[c], den, self.log_step[c]);
                        let v = vaddq_f64(input[c], vdupq_n_f64(m.base_offset[c]));
                        vsubq_f64(vmulq_f64(v, f), vdupq_n_f64(m.alternate_offset[c]))
                    });
                    convert(scaled, &p.after).map(|v| {
                        let code = vaddq_f64(vmulq_n_f64(v, self.quant), vdupq_n_f64(0.5));
                        vcvtq_u64_f64(code)
                    })
                };
                let lo = pair(false, sums.map(|s| vget_low_u32(s)));
                let hi = pair(true, sums.map(|s| vget_high_u32(s)));
                let [r, g, b] =
                    [0, 1, 2].map(|c| vqmovn_u32(vqmovn_high_u64(vqmovn_u64(lo[c]), hi[c])));
                vst3_u16(out.as_mut_ptr().cast(), uint16x4x3_t(r, g, b));
            }
        }
    }
}
