// SPDX-License-Identifier: LGPL-3.0-or-later
//! Explicit recovery for Huawei files with a readable scalar gain image
//! and missing calibration. Ordinary ISO decoding never calls this module.
use super::{
    Compositor, Container, Format, GainMap, HdrImage, Invalid, Result, check_brand, grid,
    with_coded,
};
use heif_core::{HuaweiGainMap, IsoGainMapMetadata, PrimaryItem};

/// External calibration for the damaged Huawei profile. No default is
/// provided. Borrowing a curve from another photograph is an approximation.
#[derive(Clone, Copy, Debug)]
pub struct HuaweiGainCurve {
    /// Minimum log2 gain.
    pub minimum: f64,
    /// Maximum log2 gain.
    pub maximum: f64,
    pub gamma: f64,
    pub base_offset: f64,
    pub alternate_offset: f64,
}

impl HuaweiGainCurve {
    fn metadata(self, stops: f64) -> Result<IsoGainMapMetadata> {
        if !(-32.0..=32.0).contains(&self.minimum)
            || !(self.minimum..=32.0).contains(&self.maximum)
            || !self.gamma.is_finite()
            || self.gamma <= 0.0
            || !self.gamma.recip().is_finite()
            || ![self.base_offset, self.alternate_offset]
                .iter()
                .all(|x| x.is_finite() && x.abs() <= i32::MAX as f64)
        {
            return Err(Invalid("Huawei gain curve"));
        }
        Ok(IsoGainMapMetadata {
            channels: 1,
            use_base_colour_space: true,
            base_hdr_headroom: 0.,
            alternate_hdr_headroom: stops,
            gain_map_min: [self.minimum; 3],
            gain_map_max: [self.maximum; 3],
            gamma: [self.gamma; 3],
            base_offset: [self.base_offset; 3],
            alternate_offset: [self.alternate_offset; 3],
        })
    }
}

fn input(data: &[u8], threads: u32) -> Result<HuaweiGainMap<'_>> {
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    check_brand(data)?;
    HuaweiGainMap::parse(data).map_err(Container)
}

fn decode(item: PrimaryItem<'_>, headroom: f32) -> Result<GainMap> {
    let pixels = luma_image(item)?;
    Ok(GainMap {
        width: pixels.width,
        height: pixels.height,
        samples: pixels.bytes,
        headroom: Some(headroom),
    })
}

pub(super) fn luma_image(item: PrimaryItem<'_>) -> Result<heif_pixels::Output> {
    with_coded(item, 1, None, |picture| {
        let view = picture.view();
        let (width, height) = (view.width(), view.height());
        grid::check_neutral(&view, width as usize, height as usize, 0)?;
        let mut samples = heif_pixels::reserve_pixels(width as usize * height as usize)?;
        for y in 0..height as usize {
            samples.extend_from_slice(view.row(0, y).ok_or(Invalid("gain luma extent"))?);
        }
        Ok(heif_pixels::Output {
            width,
            height,
            bytes: samples,
            format: Format::I400,
            color: view.source_color(),
        })
    })?
}

/// Read the original Y8 gain samples without inferring a missing curve.
/// Requires the supported uncalibrated profile and neutral Cb and Cr.
pub fn decode_huawei_gain_map(data: &[u8]) -> Result<GainMap> {
    let m = input(data, 1)?;
    decode(m.image, m.alternate_hdr_headroom.exp2() as f32)
}

/// Decode the original SDR grid of the supported uncalibrated Huawei
/// profile. The private depth, focus and fragment items are excluded.
pub fn decode_huawei_sdr_with_threads(data: &[u8], threads: u32) -> Result<crate::Image> {
    Ok(grid::decode(input(data, threads)?.base, threads, None)?.into_rgb())
}

/// Compose linear RGB16 with an explicitly supplied curve and the file's
/// valid headroom. This does not recover or validate the camera's curve.
pub fn decode_huawei_hdr(data: &[u8], curve: HuaweiGainCurve) -> Result<HdrImage> {
    decode_huawei_hdr_with_threads(data, curve, 1)
}

/// As [`decode_huawei_hdr`], with a budget of 1–64 workers on the primary grid.
pub fn decode_huawei_hdr_with_threads(
    data: &[u8],
    curve: HuaweiGainCurve,
    threads: u32,
) -> Result<HdrImage> {
    let m = input(data, threads)?;
    let params = curve.metadata(m.alternate_hdr_headroom)?;
    let headroom = m.alternate_hdr_headroom.exp2() as f32;
    let map = decode(m.image, headroom)?;
    let size = (m.base.width as usize, m.base.height as usize);
    super::compose_mono(
        m.base,
        threads,
        &map,
        &params,
        size,
        false,
        super::Display::native(m.alternate_hdr_headroom),
    )
}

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
    fn fractional_each(&self, x: usize, y: usize, len: usize, mut emit: impl FnMut(usize, f32)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_strips_restart_at_the_absolute_pixel_centre() {
        let map = GainMap {
            width: 19,
            height: 13,
            headroom: None,
            samples: (0..19 * 13).map(|x| (x * 117) as u8).collect(),
        };
        let params = HuaweiGainCurve {
            minimum: 0.,
            maximum: 2.,
            gamma: 1.,
            base_offset: 0.,
            alternate_offset: 0.,
        }
        .metadata(2.)
        .unwrap();
        for (width, height) in [(39, 27), (54, 37), (75, 51)] {
            let comp = Compositor::iso(&map, &params, (width, height), true).unwrap();
            let rgb: Vec<_> = (0..3 * width).map(|x| (31 * x) as u8).collect();
            for y in 0..height {
                let mut expected = vec![0; 6 * width];
                // One-pixel calls recompute both coordinates by exact division.
                for (x, px) in expected.chunks_exact_mut(6).enumerate() {
                    comp.compose(x, y, &rgb[3 * x..3 * x + 3], px, false);
                }
                for x in [0, 1, 7, width / 2, width - 3, width - 1] {
                    let mut out = vec![0; 6 * (width - x)];
                    comp.compose(x, y, &rgb[3 * x..], &mut out, false);
                    assert_eq!(out, expected[6 * x..]);
                    let rev: Vec<_> = rgb[3 * x..].rchunks_exact(3).flatten().copied().collect();
                    comp.compose(x, y, &rev, &mut out, true);
                    assert_eq!(out, expected[6 * x..]);
                }
            }
        }
        assert!(Compositor::iso(&map, &params, (54, 45), true).is_err());
        assert!(Compositor::iso(&map, &params, (54, 37), false).is_err());
    }

    #[test]
    fn exact_factors_match_fractional_scalar_at_every_phase() {
        let params = HuaweiGainCurve {
            minimum: -2.,
            maximum: 3.5,
            gamma: 1.,
            base_offset: 0.,
            alternate_offset: 0.,
        }
        .metadata(2.)
        .unwrap();
        for (w, h, width, height) in [
            (7, 5, 17, 12),
            (8, 7, 17, 15),
            (9, 6, 35, 23),
            (19, 13, 54, 37),
            (47, 27, 95, 54),
            (1406, 968, 4000, 2754),
        ] {
            let map = GainMap {
                width: w as u32,
                height: h as u32,
                headroom: None,
                samples: (0..w * h)
                    .map(|i| match (i / 37) % 5 {
                        0 => 0,
                        1 => 255,
                        _ => (i * 197 + i / 11) as u8,
                    })
                    .collect(),
            };
            let c = Compositor::iso(&map, &params, (width, height), true).unwrap();
            for y in [0, 1, 2, 3, height / 2, height - 3, height - 2, height - 1] {
                let mut reference = vec![0.; width];
                c.fractional_each(0, y, width, |i, f| reference[i] = f);
                for x in [0, 1, 2, 7, 8, width / 2, width - 9, width - 8, width - 1] {
                    for end in [width, (x + 511).min(width), (x + 512).min(width)] {
                        let mut out = vec![0.; end - x];
                        c.fractional_factors(x, y, &mut out);
                        assert_eq!(out, reference[x..end], "({x},{y}) to {end}");
                    }
                }
            }
        }
    }
}
