// SPDX-License-Identifier: LGPL-3.0-or-later
use super::Strip;
use crate::hdr::neon::write_rgb;
use std::arch::aarch64::*;

impl Strip<'_> {
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn run<const S: usize>(&self, src: &[u8], dst: &mut [u8]) {
        // SAFETY: vector_row verifies the feature, vertical weights and
        // all spans, including 16 bytes at both scaled map row pointers.
        unsafe {
            let (left, weight) = if S == 2 {
                ([0, 0, 3, 3, 6, 6, 9, 9], [1, 3, 1, 3, 1, 3, 1, 3])
            } else {
                ([0, 0, 0, 0, 3, 3, 3, 3], [1, 3, 5, 7, 1, 3, 5, 7])
            };
            let taps = vld1_u8(left.as_ptr());
            let wx1 = vld1_u8(weight.as_ptr());
            let wx0 = vsub_u8(vdup_n_u8((2 * S) as u8), wx1);
            let wy = self.dy as u16;
            for (i, out) in dst.chunks_exact_mut(48).enumerate() {
                let p = if self.flip {
                    src.len() - 24 * (i + 1)
                } else {
                    24 * i
                };
                let uint8x8x3_t(r, g, b) = vld3_u8(src.as_ptr().add(p));
                let pixels = [r, g, b].map(|v| {
                    let row = if self.flip { vrev64_u8(v) } else { v };
                    let mut bytes = [0; 8];
                    vst1_u8(bytes.as_mut_ptr(), row);
                    bytes
                });
                let at = 24 * i / S;
                let top = self.top.as_ptr().add(at);
                let indices = if S == 1 {
                    let uint8x8x3_t(r, g, b) = vld3_u8(top);
                    [vmovl_u8(r), vmovl_u8(g), vmovl_u8(b)]
                } else {
                    let a = vld1q_u8(top);
                    let b = vld1q_u8(self.bottom.as_ptr().add(at));
                    [0, 1, 2].map(|c| {
                        let l = vadd_u8(taps, vdup_n_u8(c));
                        let r = vadd_u8(l, vdup_n_u8(3));
                        // No intermediate rounding. The largest index
                        // for quarter-size maps is 255 * 8 * 8 = 16320.
                        let row =
                            |v| vmlal_u8(vmull_u8(vqtbl1_u8(v, l), wx0), vqtbl1_u8(v, r), wx1);
                        vmlaq_n_u16(vmulq_n_u16(row(a), (2 * S) as u16 - wy), row(b), wy)
                    })
                };
                let indices = indices.map(|v| {
                    let mut values = [0; 8];
                    vst1q_u16(values.as_mut_ptr(), v);
                    values
                });
                // NEON has no general f32 gather. Look up each curve
                // independently and retain vector arithmetic up to ST3.
                for (k, part) in out.chunks_exact_mut(24).enumerate() {
                    let linear = [0, 1, 2].map(|c| {
                        let curve = &self.curves[c];
                        let base: [f32; 4] =
                            std::array::from_fn(|j| curve.base[pixels[c][4 * k + j] as usize]);
                        let gain: [f32; 4] =
                            std::array::from_fn(|j| curve.factor[indices[c][4 * k + j] as usize]);
                        let v = vmulq_f32(vld1q_f32(base.as_ptr()), vld1q_f32(gain.as_ptr()));
                        vaddq_f32(v, vdupq_n_f32(curve.bias - 0.5))
                    });
                    write_rgb(self.matrix, linear, part);
                }
            }
        }
    }
}
