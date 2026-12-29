// SPDX-License-Identifier: LGPL-3.0-or-later
//! Wide-word conversion for 4:2:0 HDR bases and full-range 4:4:4 layers.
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

#[target_feature(enable = "neon")]
pub(super) unsafe fn full_444<const B: usize, const LE: bool>(
    dst: &mut [u8],
    [y, u, v]: [&[u8]; 3],
    [r, gu, gv, b]: [f32; 4],
    max: u16,
    gbr: bool,
    fused: bool,
) -> usize {
    let n = y.len() / 16 * 8;
    assert!(matches!(B, 6 | 8) && u.len() >= 2 * n && v.len() >= 2 * n && dst.len() / B >= n);
    // SAFETY: every load covers eight words. Each interleaved store writes
    // 8 * B bytes in the checked output. NEON permits unaligned access.
    unsafe {
        let limit = vdupq_n_u16(max);
        let half = f32::from(max / 2 + 1);
        let endian = |x| {
            if LE {
                x
            } else {
                vreinterpretq_u16_u8(vrev16q_u8(vreinterpretq_u8_u16(x)))
            }
        };
        for x in (0..n).step_by(8) {
            let l = vld1q_u16(y.as_ptr().add(2 * x).cast());
            let cb = vld1q_u16(u.as_ptr().add(2 * x).cast());
            let cr = vld1q_u16(v.as_ptr().add(2 * x).cast());
            let [red, green, blue] = if gbr {
                [cr, l, cb]
            } else {
                let convert = |l, u, v| {
                    let load = |p| vcvtq_f32_u32(vmovl_u16(p));
                    let luma = load(l);
                    let cb = vsubq_f32(load(u), vdupq_n_f32(half));
                    let cr = vsubq_f32(load(v), vdupq_n_f32(half));
                    let add = |a, c, k| {
                        if fused {
                            vfmaq_n_f32(a, c, k)
                        } else {
                            vaddq_f32(a, vmulq_n_f32(c, k))
                        }
                    };
                    let round = |p| vqmovn_u32(vcvtq_u32_f32(vaddq_f32(p, vdupq_n_f32(0.5))));
                    [
                        round(add(luma, cr, r)),
                        round(add(add(luma, cb, gu), cr, gv)),
                        round(add(luma, cb, b)),
                    ]
                };
                let lo = convert(vget_low_u16(l), vget_low_u16(cb), vget_low_u16(cr));
                let hi = convert(vget_high_u16(l), vget_high_u16(cb), vget_high_u16(cr));
                let channel = |c: usize| vminq_u16(vcombine_u16(lo[c], hi[c]), limit);
                [channel(0), channel(1), channel(2)]
            };
            let (r, g, b) = (endian(red), endian(green), endian(blue));
            let out = dst.as_mut_ptr().add(B * x).cast();
            if B == 6 {
                vst3q_u16(out, uint16x8x3_t(r, g, b));
            } else {
                vst4q_u16(out, uint16x8x4_t(r, g, b, endian(limit)));
            }
        }
    }
    n
}
