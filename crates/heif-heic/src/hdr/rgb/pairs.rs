// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Colour, Curve};

// The same monotone input transfer curve and gain table apply to all
// channels. Checking both extremes for each multiplier also proves
// that the final quantization never saturates.
pub(super) fn shared_half(curves: &[Curve; 3]) -> bool {
    let c = &curves[0];
    c.factor.len() == 4096
        && curves[1..]
            .iter()
            .all(|v| v.base == c.base && v.factor == c.factor && v.bias == c.bias)
        && c.factor.iter().all(|&factor| {
            factor >= 0.0
                && c.base[0] * factor + c.bias >= 0.0
                && c.base[255] * factor + c.bias < 65536.0
        })
}

impl Colour<'_> {
    // Aligned left-to-right strip of a 2x RGB map. Pair odd x with x+1:
    // their horizontal weights are (3,1) and (1,3) on the same two samples.
    pub(super) fn pairs<const SHARED: bool>(
        &self,
        a: &[u8],
        b: &[u8],
        dy: usize,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
    ) {
        let n = src.len() / 6;
        if n == 0 {
            return;
        }
        let first = x / 2;
        let end = first + n;
        let dy = dy as u64;
        assert!(dy <= 3 && (!SHARED || self.shared_half));
        let factors: [&[f32; 4096]; 3] = self.curves.each_ref().map(|c| {
            c.factor
                .as_slice()
                .try_into()
                .expect("half-size gain table")
        });
        let pack = |s: &[u8]| u64::from(s[0]) | (u64::from(s[1]) << 16) | (u64::from(s[2]) << 32);
        let vertical = |top: &[u8], bottom: &[u8]| (4 - dy) * pack(top) + dy * pack(bottom);
        let at = |i: usize| vertical(&a[3 * i..], &b[3 * i..]);
        let emit = |rgb: &[u8], out: &mut [u8], gain: u64| {
            for c in 0..3 {
                let table = if SHARED { 0 } else { c };
                let curve = &self.curves[table];
                // No carries between lanes: at most 4*255 vertically,
                // 16*255 horizontally. Each index fits into 12 bits.
                let idx = ((gain >> (16 * c)) & 4095) as usize;
                let factor = factors[table][idx];
                let v = curve.base[usize::from(rgb[c])] * factor + curve.bias;
                let code = if SHARED {
                    // SAFETY: shared_half checks both ends of the monotone
                    // sRGB table at each gain. The nonnegative multiplier
                    // guarantees every result is in [0, 65536).
                    unsafe { v.to_int_unchecked::<u16>() }
                } else {
                    v as u16
                };
                out[2 * c..2 * c + 2].copy_from_slice(&code.to_le_bytes());
            }
        };
        let mut left = at(first);
        emit(src, dst, 3 * left + at(first.saturating_sub(1)));
        let start = 3 * (first + 1);
        let top = a[start..3 * end].chunks_exact(3);
        let bottom = b[start..3 * end].chunks_exact(3);
        let pixels = src[3..].chunks_exact(6).zip(dst[6..].chunks_exact_mut(12));
        for ((rgb, d), (u, v)) in pixels.zip(top.zip(bottom)) {
            let right = vertical(u, v);
            emit(&rgb[..3], &mut d[..6], 3 * left + right);
            emit(&rgb[3..], &mut d[6..], 3 * right + left);
            left = right;
        }
        let i = src.len() - 3;
        emit(
            &src[i..],
            &mut dst[2 * i..],
            3 * left + at(end.min(a.len() / 3 - 1)),
        );
    }
}
