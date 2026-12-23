// SPDX-License-Identifier: LGPL-3.0-or-later
//! Three independent gain channels. Only convert primaries once all three
//! linear channels are reconstructed, before clipping or quantization.
use super::{Colour, Curve};
use crate::hdr::display::Matrix;

#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(target_arch = "aarch64")]
mod neon;

struct Strip<'a> {
    matrix: &'a Matrix,
    curves: &'a [Curve; 3],
    top: &'a [u8],
    bottom: &'a [u8],
    dy: usize,
    flip: bool,
}

impl Colour<'_> {
    pub(super) fn vector_row(
        &self,
        matrix: &Matrix,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        (a, b, dy): (&[u8], &[u8], usize),
    ) -> bool {
        #[cfg(target_arch = "x86_64")]
        if !is_x86_feature_detected!("avx2") {
            return false;
        }
        #[cfg(target_arch = "aarch64")]
        if !std::arch::is_aarch64_feature_detected!("neon") {
            return false;
        }

        // Align the first pixel with the start of an interpolation interval.
        // At 2x the weights are (3,1), (1,3). At 4x the first pair is (7,1).
        let s = self.scale;
        let n = src.len() / 3;
        let first = (s / 2 + s - x % s) % s;
        if n < first + 8 {
            return false;
        }
        assert_eq!(a.len(), b.len());
        assert_eq!(dst.len(), 6 * n);
        assert!(dy < 2 * s);
        let at = (x + first) / s * 3;
        let bytes = if s == 1 { 24 } else { 16 };
        let available = a.len().saturating_sub(at);
        if available < bytes {
            return false;
        }
        let blocks = ((n - first) / 8).min(1 + (available - bytes) / (24 / s));
        let end = first + blocks * 8;
        let part = |i, j| {
            if flip {
                &src[3 * (n - j)..3 * (n - i)]
            } else {
                &src[3 * i..3 * j]
            }
        };
        if first != 0 {
            self.scalar(x, part(0, first), &mut dst[..6 * first], flip, (a, b, dy));
        }
        let strip = Strip {
            matrix,
            curves: &self.curves,
            top: &a[at..],
            bottom: &b[at..],
            dy,
            flip,
        };
        let pixels = part(first, end);
        let target = &mut dst[6 * first..6 * end];
        // SAFETY: checked CPU features above. Each block consumes 24 input
        // and 48 output bytes. The last gain load, at (blocks-1)*24/s,
        // has at least 'bytes' available in each row. dy is in 0..2*s.
        unsafe {
            match s {
                1 => strip.run::<1>(pixels, target),
                2 => strip.run::<2>(pixels, target),
                4 => strip.run::<4>(pixels, target),
                _ => unreachable!(),
            }
        }
        if end < n {
            self.scalar(x + end, part(end, n), &mut dst[6 * end..], flip, (a, b, dy));
        }
        true
    }
}

#[cfg(test)]
mod tests;
