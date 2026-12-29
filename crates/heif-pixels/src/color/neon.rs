// SPDX-License-Identifier: LGPL-3.0-or-later
//! NEON RGB24 conversion for 8/10/12-bit YCbCr rows.
use std::arch::aarch64::*;

// Full-range I420. Compute chroma offsets once per 2×2 block when
// expanding staged Grid pairs. The ordinary row writer shares the kernel.
#[inline]
#[target_feature(enable = "neon")]
unsafe fn blocks<const ROWS: usize>(
    rows: [(&[u8], *mut u8); ROWS],
    n: usize,
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
) {
    debug_assert!(n % 16 == 0);
    assert!(u.len() >= n / 2 && v.len() >= n / 2);
    assert!(rows.iter().all(|(y, _)| y.len() >= n));
    let [r, gu, gv, b] = coeff.map(|c| c as i16);
    // SAFETY: each caller supplies 3*n writable bytes per output row.
    // The checks above cover all 16 luma and eight chroma loads.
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
            for &(y, out) in &rows {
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
        }
    }
}

#[target_feature(enable = "neon")]
pub(super) unsafe fn tile_pair(
    stride: usize,
    dst: &mut [u8],
    first: &[u8],
    second: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [i32; 4],
) {
    let w = first.len();
    let n = w & !15;
    assert_eq!(second.len(), w);
    let (top, bottom) = dst.split_at_mut(stride);
    let top = &mut top[..3 * w];
    let bottom = &mut bottom[..3 * w];
    // SAFETY: both output slices are disjoint, valid for 3*w bytes each,
    // and n is the largest multiple of 16 not greater than w.
    unsafe {
        blocks(
            [(first, top.as_mut_ptr()), (second, bottom.as_mut_ptr())],
            n,
            u,
            v,
            coeff,
        );
    }
    for (y, out) in [(first, top), (second, bottom)] {
        super::full_row::<0>(&mut out[3 * n..], &y[n..], &u[n / 2..], &v[n / 2..], coeff);
    }
}

#[target_feature(enable = "neon")]
pub(super) unsafe fn row(dst: &mut Vec<u8>, y: &[u8], u: &[u8], v: &[u8], coeff: [i32; 4]) {
    let n = y.len() & !15;
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    // SAFETY: the checked spare capacity covers all 3*n initialized bytes.
    unsafe {
        blocks([(y, out)], n, u, v, coeff);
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

// Limited I420. Each chroma sample contributes to four luma samples.
// Compute the four independent products once and add green in two steps.
#[target_feature(enable = "neon")]
pub(super) unsafe fn limited_blocks<const SHIFT: i32>(
    dst: &mut [std::mem::MaybeUninit<u8>],
    rows: [&[u8]; 2],
    u: &[u8],
    v: &[u8],
    [r, gu, gv, b]: [f32; 4],
) {
    let bytes = if SHIFT == 0 { 1 } else { 2 };
    let width = rows[0].len() / bytes;
    let n = width / 16 * 16;
    assert!(rows[1].len() >= n * bytes && dst.len() >= 6 * width);
    assert!(u.len() >= n / 2 * bytes && v.len() >= n / 2 * bytes);
    let out = dst.as_mut_ptr().cast::<u8>();
    // SAFETY: NEON is enabled. Each iteration reads eight Cb/Cr and
    // sixteen luma per row using byte loads. It writes 48 bytes per row
    // into the checked destination without touching the final tail.
    unsafe {
        let load = |p: *const u8| {
            if SHIFT == 0 {
                vmovl_u8(vld1_u8(p))
            } else {
                vreinterpretq_u16_u8(vld1q_u8(p))
            }
        };
        let offsets = |cb, cr| {
            let chroma = |c| {
                let d = vsubl_u16(c, vdup_n_u16(128 << SHIFT));
                vmulq_n_f32(vcvtq_f32_s32(vreinterpretq_s32_u32(d)), 1.1429)
            };
            let (cb, cr) = (chroma(cb), chroma(cr));
            [
                vmulq_n_f32(cr, r),
                vmulq_n_f32(cb, gu),
                vmulq_n_f32(cr, gv),
                vmulq_n_f32(cb, b),
            ]
        };
        let convert = |l, [dr, cbu, crv, db]: [float32x4_t; 4]| {
            let y = vcvtq_f32_u32(vmovl_u16(l));
            let y = vmulq_n_f32(vsubq_f32(y, vdupq_n_f32((16 << SHIFT) as f32)), 1.1689);
            let quant = |c| vqmovn_u32(vcvtq_u32_f32(vaddq_f32(c, vdupq_n_f32(0.5))));
            [
                quant(vaddq_f32(y, dr)),
                quant(vaddq_f32(vaddq_f32(y, cbu), crv)),
                quant(vaddq_f32(y, db)),
            ]
        };
        for x in (0..n).step_by(16) {
            let cb = load(u.as_ptr().add(x / 2 * bytes));
            let cr = load(v.as_ptr().add(x / 2 * bytes));
            let lo = offsets(vget_low_u16(cb), vget_low_u16(cr));
            let hi = offsets(vget_high_u16(cb), vget_high_u16(cr));
            for (j, row) in rows.iter().enumerate() {
                let p = row.as_ptr().add(x * bytes);
                let (a, b) = (load(p), load(p.add(8 * bytes)));
                let side = |l| {
                    let first = convert(vget_low_u16(l), lo);
                    let last = convert(vget_high_u16(l), hi);
                    let channel = |c: usize| {
                        let pair = vcombine_u16(first[c], last[c]);
                        vqmovn_u16(vshlq_u16(pair, vdupq_n_s16(-(SHIFT as i16))))
                    };
                    [channel(0), channel(1), channel(2)]
                };
                let even = side(vuzp1q_u16(a, b));
                let odd = side(vuzp2q_u16(a, b));
                let pack = |c: usize| {
                    let halves = vzip_u8(even[c], odd[c]);
                    vcombine_u8(halves.0, halves.1)
                };
                vst3q_u8(
                    out.add((j * width + x) * 3),
                    uint8x16x3_t(pack(0), pack(1), pack(2)),
                );
            }
        }
    }
}

// Limited 4:2:0, and both ranges of 4:2:2 and 4:4:4. Preserve the scalar
// operation order, in particular the two separate green additions.
// Full-range BT.601 and the unspecified-matrix fallback have identical
// red and blue coefficients. With integer luma their rounded offsets fit
// Q14 for all 8-bit samples, except the positive tie 125 * 1.772 = 221.5.
// Correct that tie explicitly. Green has two products, and their rounding
// can depend on luma. Retain the original order and both f32 roundings.
#[target_feature(enable = "neon")]
unsafe fn full_601(dst: *mut u8, y: &[u8], u: &[u8], v: &[u8], gu: f32, gv: f32) {
    let n = y.len() / 8 * 8;
    debug_assert!(u.len() >= n && v.len() >= n);
    // SAFETY: float() validated the chroma lengths and reserved 3*n
    // bytes. The last incomplete vector is still handled by float_row.
    unsafe {
        for x in (0..n).step_by(8) {
            let load = |p: &[u8]| vld1_u8(p.as_ptr().add(x));
            let center = |p| vreinterpretq_s16_u16(vsubl_u8(load(p), vdup_n_u8(128)));
            let l = vreinterpretq_s16_u16(vmovl_u8(load(y)));
            let cb = center(u);
            let cr = center(v);
            let dr = vqrdmulhq_n_s16(vaddq_s16(cr, cr), 22970);
            let db = vqrdmulhq_n_s16(vaddq_s16(cb, cb), 29032);
            let tie = vreinterpretq_s16_u16(vceqq_s16(cb, vdupq_n_s16(125)));
            let red = vqmovun_s16(vaddq_s16(l, dr));
            let blue = vqmovun_s16(vaddq_s16(l, vsubq_s16(db, tie)));
            let green = |y, u, v| {
                let expand = |val| vcvtq_f32_s32(vmovl_s16(val));
                let a = vaddq_f32(expand(y), vmulq_n_f32(expand(u), gu));
                let g = vaddq_f32(a, vmulq_n_f32(expand(v), gv));
                vmovn_u32(vcvtq_u32_f32(vaddq_f32(g, vdupq_n_f32(0.5))))
            };
            let lo = green(vget_low_s16(l), vget_low_s16(cb), vget_low_s16(cr));
            let hi = green(vget_high_s16(l), vget_high_s16(cb), vget_high_s16(cr));
            let rgb = uint8x8x3_t(red, vqmovn_u16(vcombine_u16(lo, hi)), blue);
            vst3_u8(dst.add(3 * x), rgb);
        }
    }
}

#[target_feature(enable = "neon")]
pub(super) unsafe fn float<const SHIFT: i32, const SUB: bool>(
    dst: &mut Vec<u8>,
    y: &[u8],
    u: &[u8],
    v: &[u8],
    coeff: [f32; 4],
    full: bool,
) {
    let div = if SUB { 2 } else { 1 };
    let bytes = if SHIFT == 0 { 1 } else { 2 };
    let width = y.len() / bytes;
    let n = width / (8 * div) * (8 * div);
    let chroma_bytes = width.div_ceil(div) * bytes;
    assert!(u.len() >= chroma_bytes && v.len() >= chroma_bytes);
    let out = dst.spare_capacity_mut()[..3 * n].as_mut_ptr().cast::<u8>();
    let [r, gu, gv, b] = coeff;
    // SAFETY: the caller checked NEON. For every eight chroma samples
    // consume one or two groups of eight luma and store 24 bytes per group.
    unsafe {
        let load = |row: &[u8], index: usize| {
            let ptr = row.as_ptr().add(index * bytes);
            if SHIFT == 0 {
                vmovl_u8(vld1_u8(ptr))
            } else {
                // Byte loads also support odd plane offsets.
                vreinterpretq_u16_u8(vld1q_u8(ptr))
            }
        };
        let convert = |l, cb, cr| {
            let centered = |c| {
                // Widen before subtracting, so even unmasked u16 input
                // produces the same signed difference as the scalar path.
                let diff = vsubl_u16(c, vdup_n_u16(128 << SHIFT));
                vcvtq_f32_s32(vreinterpretq_s32_u32(diff))
            };
            let mut l = vcvtq_f32_u32(vmovl_u16(l));
            let (mut cb, mut cr) = (centered(cb), centered(cr));
            if !full {
                l = vmulq_n_f32(vsubq_f32(l, vdupq_n_f32((16 << SHIFT) as f32)), 1.1689);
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
        if SHIFT == 0 && !SUB && full && r == 1.402 && b == 1.772 {
            full_601(out, y, u, v, gu, gv);
        } else {
            for i in (0..n / div).step_by(8) {
                let cb = load(u, i);
                let cr = load(v, i);
                let store = |x, a, b| {
                    let l = load(y, x);
                    let lo = convert(vget_low_u16(l), vget_low_u16(a), vget_low_u16(b));
                    let hi = convert(vget_high_u16(l), vget_high_u16(a), vget_high_u16(b));
                    let pack = |c: usize| {
                        // Round to source depth first. A negative NEON shift
                        // discards the low bits before saturating to RGB8.
                        let words = vcombine_u16(lo[c], hi[c]);
                        vqmovn_u16(vshlq_u16(words, vdupq_n_s16(-(SHIFT as i16))))
                    };
                    vst3_u8(out.add(3 * x), uint8x8x3_t(pack(0), pack(1), pack(2)));
                };
                if SUB {
                    store(2 * i, vzip1q_u16(cb, cb), vzip1q_u16(cr, cr));
                    store(2 * i + 8, vzip2q_u16(cb, cb), vzip2q_u16(cr, cr));
                } else {
                    store(i, cb, cr);
                }
            }
        }
        dst.set_len(dst.len() + 3 * n);
    }
    super::float_row::<SHIFT, SUB>(
        super::scalar_buffer(dst, width - n),
        &y[n * bytes..],
        &u[n / div * bytes..],
        &v[n / div * bytes..],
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
    fn neon_grid_pair_matches_scalar_with_unaligned_tails() {
        if !std::arch::is_aarch64_feature_detected!("neon") {
            return;
        }
        struct Pair([Vec<u8>; 4]);
        impl Planes for Pair {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                &self.0[if plane == 0 { row } else { plane + 1 }][1..]
            }
        }
        for width in (1usize..=33).chain([1018, 4096]) {
            let samples =
                |len: usize, seed: usize| (0..=len).map(|i| (i * seed + i / 19) as u8).collect();
            let p = Pair([
                samples(width, 71),
                samples(width, 149),
                samples(width.div_ceil(2), 33),
                samples(width.div_ceil(2), 213),
            ]);
            for matrix in [1, 2, 4, 5, 6, 7, 9] {
                let color = Nclx {
                    primaries: 1,
                    transfer: 13,
                    matrix,
                    full_range: true,
                };
                let view = crate::PlaneView::new(&p, width as u32, 2, color, Format::I420);
                let coeff = coefficients(matrix)
                    .unwrap()
                    .map(|c| (c * 256.).round() as i32);
                let stride = width * 3;
                let mut expected = vec![0xab; stride * 2 + 2];
                let mut actual = expected.clone();
                for i in 0..2 {
                    full_row::<0>(
                        &mut expected[1 + i * stride..1 + (i + 1) * stride],
                        p.row(0, i),
                        p.row(1, 0),
                        p.row(2, 0),
                        coeff,
                    );
                }
                assert!(view.try_write_rgb8_tile(&mut actual[1..], stride).unwrap());
                assert_eq!(actual, expected);
                assert!(view.try_write_rgb8_tile(&mut actual[3..], stride).is_err());
                let limited = view.with_container_color(Some(Nclx {
                    full_range: false,
                    ..color
                }));
                assert!(
                    !limited
                        .try_write_rgb8_tile(&mut actual[1..], stride)
                        .unwrap()
                );
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn full_range_601_all_byte_values_match_float() {
        // Every Y/Cb/Cr triplet for both coefficient sets in release.
        let u: Vec<_> = (0..65536).map(|i| i as u8).collect();
        let v: Vec<_> = (0..65536).map(|i| (i >> 8) as u8).collect();
        let mut expected = vec![0; 3 * u.len()];
        for matrix in [2, 6] {
            let mut profile = crate::ENCODE_COLOR;
            profile.matrix = matrix;
            profile.full_range = true;
            let coeff = coefficients(matrix).unwrap();
            let step = if cfg!(debug_assertions) { 31 } else { 1 };
            for y in (0..=255).step_by(step) {
                let l = vec![y; u.len()];
                float_row::<0, false>(&mut expected, &l, &u, &v, coeff, true);
                let actual = rgb(&Row([&l, &u, &v]), u.len(), 1, profile, Format::I444).unwrap();
                if let Some(i) = expected.iter().zip(&actual).position(|(a, b)| a != b) {
                    panic!(
                        "matrix={matrix}, y={y}, u={}, v={}, channel={}",
                        u[i / 3],
                        v[i / 3],
                        i % 3
                    );
                }
            }
        }
    }

    #[test]
    fn neon_matches_scalar_for_rgb8_rows() {
        if !std::arch::is_aarch64_feature_detected!("neon") {
            return;
        }
        compare::<0>([Format::I420, Format::I422, Format::I444]);
        compare::<2>([Format::I420p10, Format::I422p10, Format::I444p10]);
        compare::<4>([Format::I420p12, Format::I422p12, Format::I444p12]);
    }

    fn compare<const SHIFT: i32>(formats: [Format; 3]) {
        // Exercise every tail and, in release, all 65536 high-byte Cb/Cr
        // pairs. Vary the low bits independently of the high-byte codes.
        let pairs = if cfg!(debug_assertions) { 513 } else { 65536 };
        let samples = |n: usize, high: fn(usize) -> usize| {
            let mut row = vec![0]; // Force misaligned loads for wide inputs.
            for i in 0..n {
                let code = high(i) as u8;
                if SHIFT == 0 {
                    row.push(code);
                } else {
                    let low = ((i + i / 19) & ((1 << SHIFT) - 1)) as u16;
                    row.extend_from_slice(&((u16::from(code) << SHIFT) | low).to_ne_bytes());
                }
            }
            row
        };
        let y = samples(2 * pairs, |i| i * 71 + i / 256);
        let u = samples(pairs, |i| i);
        let v = samples(pairs, |i| i >> 8);
        for matrix in [1, 2, 4, 5, 6, 7, 9] {
            let coeff = coefficients(matrix).unwrap();
            let fixed = coeff.map(|c| (c * 256.0).round() as i32);
            for format in formats {
                let div = format.chroma_divisor();
                let bytes = format.bytes_per_sample();
                for w in (1..=33).chain([pairs * div]) {
                    let n = w.div_ceil(div) * bytes;
                    let [y, u, v] = [&y[1..][..w * bytes], &u[1..][..n], &v[1..][..n]];
                    for full in [false, true] {
                        let profile = Nclx {
                            primaries: 1,
                            transfer: 13,
                            matrix,
                            full_range: full,
                        };
                        let mut expected = vec![0; w * 3];
                        if format.chroma_divisor_y() == 2 && full {
                            full_row::<SHIFT>(&mut expected, y, u, v, fixed);
                        } else if div == 2 {
                            float_row::<SHIFT, true>(&mut expected, y, u, v, coeff, full);
                        } else {
                            float_row::<SHIFT, false>(&mut expected, y, u, v, coeff, full);
                        }
                        let actual = rgb(&Row([y, u, v]), w, 1, profile, format).unwrap();
                        assert_eq!(actual, expected, "{format:?} {matrix} {full} {w}");
                    }
                }
            }
        }
    }
}
