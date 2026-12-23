// SPDX-License-Identifier: LGPL-3.0-or-later
//! NEON RGB24 conversion for eight-bit YCbCr rows.
use std::arch::aarch64::*;

// Full-range 4:2:0. One chroma sample supplies the offsets of two pixels.
#[target_feature(enable = "neon")]
pub(super) unsafe fn row(dst: &mut Vec<u8>, y: &[u8], u: &[u8], v: &[u8], coeff: [i32; 4]) {
    let n = y.len() & !15;
    assert!(u.len() >= n / 2 && v.len() >= n / 2);
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    let [r, gu, gv, b] = coeff.map(|c| c as i16);
    // SAFETY: the caller checked NEON. Each iteration reads 16 Y samples
    // and eight Cb and Cr samples, then writes 48 initialized bytes.
    unsafe {
        for x in (0..n).step_by(16) {
            let chroma = |p: &[u8]| {
                vreinterpretq_s16_u16(vsubl_u8(vld1_u8(p.as_ptr().add(x / 2)), vdup_n_u8(128)))
            };
            let cb = chroma(u);
            let cr = chroma(v);
            // Rounded doubling high multiply of c << 7 equals
            // (c * k + 128) >> 8. Round green once, after both terms.
            let dr = vqrdmulhq_n_s16(vshlq_n_s16::<7>(cr), r);
            let db = vqrdmulhq_n_s16(vshlq_n_s16::<7>(cb), b);
            let green = |a, b| vrshrn_n_s32::<8>(vmlal_n_s16(vmull_n_s16(a, gu), b, gv));
            let dg = vcombine_s16(
                green(vget_low_s16(cb), vget_low_s16(cr)),
                green(vget_high_s16(cb), vget_high_s16(cr)),
            );
            let l = vld1q_u8(y.as_ptr().add(x));
            let lo = vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(l)));
            let hi = vreinterpretq_s16_u16(vmovl_u8(vget_high_u8(l)));
            let add = |offset| {
                vcombine_u8(
                    vqmovun_s16(vaddq_s16(lo, vzip1q_s16(offset, offset))),
                    vqmovun_s16(vaddq_s16(hi, vzip2q_s16(offset, offset))),
                )
            };
            vst3q_u8(out.add(3 * x), uint8x16x3_t(add(dr), add(dg), add(db)));
        }
        dst.set_len(dst.len() + 3 * n);
    }
    super::full_row::<0>(
        super::scalar_buffer(dst, y.len() - n),
        &y[n..],
        &u[n / 2..],
        &v[n / 2..],
        coeff,
    );
}

// Limited 4:2:0, and both ranges of 4:2:2 and 4:4:4. Preserve the scalar
// operation order, in particular the two separate green additions.
#[target_feature(enable = "neon")]
pub(super) unsafe fn float<const SUB: bool>(
    dst: &mut Vec<u8>,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [f32; 4],
    full: bool,
) {
    let div = if SUB { 2 } else { 1 };
    let n = y.len() / (8 * div) * (8 * div);
    assert!(u.len() >= n / div && v.len() >= n / div);
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    let [r, gu, gv, b] = coeff;
    // SAFETY: the caller checked NEON. For every eight chroma samples
    // consume one or two groups of eight luma and store 24 bytes per group.
    unsafe {
        let convert = |l, cb, cr| {
            let widen = |c| vcvtq_f32_s32(vmovl_s16(c));
            let (mut l, mut cb, mut cr) = (widen(l), widen(cb), widen(cr));
            if !full {
                l = vmulq_n_f32(vsubq_f32(l, vdupq_n_f32(16.)), 1.1689);
                cb = vmulq_n_f32(cb, 1.1429);
                cr = vmulq_n_f32(cr, 1.1429);
            }
            let quant = |value| vqmovn_u32(vcvtq_u32_f32(vaddq_f32(value, vdupq_n_f32(0.5))));
            [
                quant(vaddq_f32(l, vmulq_n_f32(cr, r))),
                quant(vaddq_f32(
                    vaddq_f32(l, vmulq_n_f32(cb, gu)),
                    vmulq_n_f32(cr, gv),
                )),
                quant(vaddq_f32(l, vmulq_n_f32(cb, b))),
            ]
        };
        for i in (0..n / div).step_by(8) {
            let chroma = |p: &[u8]| {
                vreinterpretq_s16_u16(vsubl_u8(vld1_u8(p.as_ptr().add(i)), vdup_n_u8(128)))
            };
            let cb = chroma(u);
            let cr = chroma(v);
            let store = |x, a, b| {
                let l = vreinterpretq_s16_u16(vmovl_u8(vld1_u8(y.as_ptr().add(x))));
                let lo = convert(vget_low_s16(l), vget_low_s16(a), vget_low_s16(b));
                let hi = convert(vget_high_s16(l), vget_high_s16(a), vget_high_s16(b));
                let pack = |c: usize| vqmovn_u16(vcombine_u16(lo[c], hi[c]));
                vst3_u8(out.add(3 * x), uint8x8x3_t(pack(0), pack(1), pack(2)));
            };
            if SUB {
                store(2 * i, vzip1q_s16(cb, cb), vzip1q_s16(cr, cr));
                store(2 * i + 8, vzip2q_s16(cb, cb), vzip2q_s16(cr, cr));
            } else {
                store(i, cb, cr);
            }
        }
        dst.set_len(dst.len() + 3 * n);
    }
    super::float_row::<0, SUB>(
        super::scalar_buffer(dst, y.len() - n),
        &y[n..],
        &u[n / div..],
        &v[n / div..],
        coeff,
        full,
    );
}

#[cfg(test)]
mod tests {
    use super::super::{Format, Nclx, Planes, coefficients, float_row, full_row, rgb};

    struct Row<'a>([&'a [u8]; 3]);
    impl Planes for Row<'_> {
        fn row(&self, plane: usize, row: usize) -> &[u8] {
            assert_eq!(row, 0);
            self.0[plane]
        }
    }

    #[test]
    fn neon_matches_scalar_for_rgb8_rows() {
        if !std::arch::is_aarch64_feature_detected!("neon") {
            return;
        }
        // Cover each remainder at two vector widths. Release additionally
        // enumerates all 65536 Cb/Cr pairs with varying luma.
        let pairs = if cfg!(debug_assertions) { 513 } else { 65536 };
        let y: Vec<_> = (0..2 * pairs).map(|i| (i * 71 + i / 256) as u8).collect();
        let u: Vec<_> = (0..pairs).map(|i| i as u8).collect();
        let v: Vec<_> = (0..pairs).map(|i| ((i * 241) >> 8) as u8).collect();
        for matrix in [1, 2, 4, 5, 6, 7, 9] {
            let coeff = coefficients(matrix).unwrap();
            let fixed = coeff.map(|c| (c * 256.0).round() as i32);
            for format in [Format::I420, Format::I422, Format::I444] {
                let div = format.chroma_divisor();
                for w in (1..=33).chain([pairs * div]) {
                    let n = w.div_ceil(div);
                    let [y, u, v] = [&y[..w], &u[..n], &v[..n]];
                    for full in [false, true] {
                        let profile = Nclx {
                            primaries: 1,
                            transfer: 13,
                            matrix,
                            full_range: full,
                        };
                        let mut expected = vec![0; w * 3];
                        if format == Format::I420 && full {
                            full_row::<0>(&mut expected, y, u, v, fixed);
                        } else if div == 2 {
                            float_row::<0, true>(&mut expected, y, u, v, coeff, full);
                        } else {
                            float_row::<0, false>(&mut expected, y, u, v, coeff, full);
                        }
                        let actual = rgb(&Row([y, u, v]), w, 1, profile, format).unwrap();
                        assert_eq!(actual, expected, "{format:?} {matrix} {full} {w}");
                    }
                }
            }
        }
    }
}
