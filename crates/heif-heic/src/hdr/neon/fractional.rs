// SPDX-License-Identifier: LGPL-3.0-or-later
//! Exact pixel-centre interpolation for independently rounded map axes.
use super::*;

#[target_feature(enable = "neon")]
pub(super) unsafe fn fill(c: &Compositor<'_>, x: usize, y: usize, out: &mut [f32]) -> bool {
    let (width, height) = c.size;
    let w = c.map.width as usize;
    let h = c.map.height as usize;
    // The four adjacent pairs must fit in an eight-byte window. Bound the
    // vertical weights to u16 and column arithmetic to signed 32-bit lanes.
    if w < 8
        || 2 * w > width
        || width > i32::MAX as usize / 8
        || height > u16::MAX as usize / 2
        || out.len() % 4 != 0
    {
        return false;
    }
    let dx = 2 * width;
    let dy = 2 * height;
    let v = ((2 * y + 1) * h).saturating_sub(height).min((h - 1) * dy);
    let j = v / dy;
    let k = (j + 1).min(h - 1);
    let a = &c.map.samples[j * w..(j + 1) * w];
    let b = &c.map.samples[k * w..(k + 1) * w];
    let t = (v % dy) as u16;
    let start = ((2 * x + 1) * w) as i64 - width as i64;
    let first = start.div_euclid(dx as i64) as i32;
    let rem = start.rem_euclid(dx as i64) as usize;
    let offsets = [0, 1, 2, 3].map(|i| (rem + 2 * w * i) as u32);

    // SAFETY: NEON enabled by caller. All image loads are from eight
    // bytes wholly within a row. Other loads/stores cover four elements.
    unsafe {
        let d = vdupq_n_u32(dx as u32);
        let mut col = vdupq_n_s32(first);
        let mut phase = vld1q_u32(offsets.as_ptr());
        // At most two column boundaries lie between the four centres.
        let carry = |p: &mut uint32x4_t, col: &mut int32x4_t| {
            let wrap = vcgeq_u32(*p, d);
            *p = vsubq_u32(*p, vandq_u32(wrap, d));
            *col = vsubq_s32(*col, vreinterpretq_s32_u32(wrap));
        };
        carry(&mut phase, &mut col);
        carry(&mut phase, &mut col);
        let cols = vdupq_n_s32((8 * w / dx) as i32);
        let step = vdupq_n_u32((8 * w % dx) as u32);
        let denom = vdupq_n_f64((dx * dy) as f64 / 64.);
        let interpolate = |l, r, u| {
            // Both integer products and their sum are exact. Dividing by
            // the scaled denominator preserves scalar double rounding.
            let left = vmull_u32(l, vsub_u32(vget_low_u32(d), u));
            let pos = vdivq_f64(vcvtq_f64_u64(vmlal_u32(left, r, u)), denom);
            let n = vcvtq_u64_f64(pos);
            let f = vcvt_f32_f64(vsubq_f64(pos, vcvtq_f64_u64(n)));
            (vmovn_u64(n), f)
        };
        for block in out.chunks_exact_mut(4) {
            let at = (vgetq_lane_s32::<0>(col).max(0) as usize).min(w - 8);
            let index = vmovn_s32(vsubq_s32(col, vdupq_n_s32(at as i32)));
            let both = vcombine_s16(index, vadd_s16(index, vdup_n_s16(1)));
            let indices = vmin_u8(vqmovun_s16(both), vdup_n_u8(7));
            let load = |row: &[u8]| vmovl_u8(vtbl1_u8(vld1_u8(row.as_ptr().add(at)), indices));
            let top = load(a);
            let bottom = load(b);
            let vertical = |p, q| vmlal_n_u16(vmull_n_u16(p, dy as u16 - t), q, t);
            let l = vertical(vget_low_u16(top), vget_low_u16(bottom));
            let r = vertical(vget_high_u16(top), vget_high_u16(bottom));
            let (i, f) = interpolate(vget_low_u32(l), vget_low_u32(r), vget_low_u32(phase));
            let (j, g) = interpolate(vget_high_u32(l), vget_high_u32(r), vget_high_u32(phase));
            let mut codes = [0u32; 4];
            vst1q_u32(codes.as_mut_ptr(), vcombine_u32(i, j));
            let lo = vld1q_f32(codes.map(|n| c.gain[n as usize]).as_ptr());
            let hi = vld1q_f32(codes.map(|n| c.gain[(n as usize + 1).min(16320)]).as_ptr());
            let delta = vmulq_f32(vsubq_f32(hi, lo), vcombine_f32(f, g));
            vst1q_f32(block.as_mut_ptr(), vminq_f32(vaddq_f32(lo, delta), hi));
            col = vaddq_s32(col, cols);
            phase = vaddq_u32(phase, step);
            carry(&mut phase, &mut col);
        }
    }
    true
}
