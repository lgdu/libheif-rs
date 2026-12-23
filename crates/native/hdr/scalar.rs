// SPDX-License-Identifier: LGPL-3.0-or-later
use super::Compositor;

#[cfg(target_arch = "x86_64")]
#[path = "fractional.rs"]
mod fractional;

fn coord(pos: usize, n: usize, out: usize) -> (usize, u64) {
    let d = 2 * out as u64;
    let q = ((2 * pos + 1) as u64 * n as u64)
        .saturating_sub(out as u64)
        .min((n - 1) as u64 * d);
    ((q / d) as usize, q % d)
}

// Fractional Pura maps have independently rounded widths and heights.
// Interpolate the encoded sample at the exact pixel centre before applying
// the gain curve. Linear interpolation of LUT entries is restricted to
// unit gamma. The u64 numerator is bounded by 4 * MAX_PIXELS * 255 * 64.
impl Compositor<'_> {
    pub(super) fn fractional_row<const BOUNDED: bool>(
        &self,
        x: usize,
        y: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
    ) {
        self.fractional_each(x, y, dst.len() / 6, |i, factor| {
            let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
            self.write_pixel::<BOUNDED>(&mut dst[6 * i..6 * i + 6], &src[at..at + 3], factor);
        });
    }

    // Factors are produced in display order even for reversed RGB input.
    #[cfg(any(test, target_arch = "x86_64", target_arch = "aarch64"))]
    pub(super) fn fractional_factors(&self, x: usize, y: usize, out: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        let done = fractional::fill(self, x, y, out);
        #[cfg(not(target_arch = "x86_64"))]
        let done = 0;
        if done < out.len() {
            self.fractional_each(x + done, y, out.len() - done, |i, factor| {
                out[done + i] = factor
            });
        }
    }

    #[inline(always)]
    pub(super) fn fractional_each(
        &self,
        x: usize,
        y: usize,
        len: usize,
        mut emit: impl FnMut(usize, f32),
    ) {
        let (w, h) = (self.map.width as usize, self.map.height as usize);
        let (j, t) = coord(y, h, self.size.1);
        let a = &self.map.samples[j * w..(j + 1) * w];
        let k = (j + 1).min(h - 1);
        let b = &self.map.samples[k * w..(k + 1) * w];
        let (dx, dy) = (2 * self.size.0 as u64, 2 * self.size.1 as u64);
        let vertical = |i: usize| u64::from(a[i]) * (dy - t) + u64::from(b[i]) * t;
        // Advance the exact horizontal numerator by 2*w per output pixel.
        // Since the map is smaller, a step crosses at most one column.
        // Start from the absolute strip origin so tile boundaries and
        // reversed RGB strips have the same phases as an unsplit row.
        let initial = (2 * x + 1) as u64 * w as u64;
        let (mut p, u) = coord(x, w, self.size.0);
        let mut phase = u as i64 - (self.size.0 as u64).saturating_sub(initial) as i64;
        let mut left = vertical(p);
        let mut right = vertical((p + 1).min(w - 1));
        let denom = (dx * dy) as f64;
        for i in 0..len {
            if phase >= dx as i64 && p + 1 < w {
                phase -= dx as i64;
                p += 1;
                left = right;
                right = vertical((p + 1).min(w - 1));
            }
            let u = phase.max(0) as u64;
            phase += 2 * w as i64;
            let total = left * (dx - u) + right * u;
            let pos = (total * 64) as i64 as f64 / denom;
            let n = pos as u32 as usize;
            let lo = self.gain[n];
            let hi = self.gain[(n + 1).min(16320)];
            let factor = lo + (hi - lo) * (pos - n as f64) as f32;
            emit(i, factor.min(hi));
        }
    }
}
