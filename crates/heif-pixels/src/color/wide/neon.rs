// SPDX-License-Identifier: LGPL-3.0-or-later
//! Limited-range 10-bit 4:2:0 to packed RGB10 LE for HDR composition.
use std::arch::aarch64::*;

#[target_feature(enable = "neon")]
pub(super) unsafe fn limited_420(
    dst: &mut [u8],
    y: &[u8],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
) -> usize {
    let n = y.len() / 16 * 8;
    assert!(u.len() >= n && v.len() >= n && dst.len() / 6 >= n);
    // SAFETY: every block reads 16 luma bytes and 8 bytes per chroma
    // plane and writes 48 bytes. NEON supports unaligned loads/stores.
    // The caller selected the little-endian, NEON-capable RGB path.
    unsafe {
        for x in (0..n).step_by(8) {
            // One Cb/Cr pair supplies the even and odd luma lanes.
            // Preserve range scaling before the four fused operations.
            let expand = |words, offset, scale| {
                let delta = vreinterpretq_s32_u32(vsubl_u16(words, vdup_n_u16(offset)));
                vmulq_n_f32(vcvtq_f32_s32(delta), scale)
            };
            let cb = expand(vld1_u16(u.as_ptr().add(x).cast()), 512, 1.1429);
            let cr = expand(vld1_u16(v.as_ptr().add(x).cast()), 512, 1.1429);
            let luma = vld2_u16(y.as_ptr().add(2 * x).cast());
            let convert = |words| {
                let l = expand(words, 64, 1.1689);
                let round = |v| vmovn_u32(vcvtq_u32_f32(vaddq_f32(v, vdupq_n_f32(0.5))));
                [
                    round(vfmaq_n_f32(l, cr, r)),
                    round(vfmaq_n_f32(vfmaq_n_f32(l, cb, gu), cr, gv)),
                    round(vfmaq_n_f32(l, cb, b)),
                ]
            };
            let even = convert(luma.0);
            let odd = convert(luma.1);
            let channel = |c: usize| {
                let pair = vzip_u16(even[c], odd[c]);
                vminq_u16(vcombine_u16(pair.0, pair.1), vdupq_n_u16(1023))
            };
            let rgb = uint16x8x3_t(channel(0), channel(1), channel(2));
            vst3q_u16(dst.as_mut_ptr().add(6 * x).cast(), rgb);
        }
    }
    n
}
