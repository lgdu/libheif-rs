// SPDX-License-Identifier: LGPL-3.0-or-later
//! Full-colour gain maps. The map is a data texture. Its decoded RGB
//! samples are interpolated in the encoded domain, with no display TRC.
use super::{
    Compose, Compositor, IsoGainMapMetadata, Result, Transform, Unsupported, gain_pixels, index,
    iso_item, render_hdr,
};
use crate::HdrImage;
mod pairs;
pub(super) mod rows;
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
mod vector;
use pairs::shared_half;
use rows::Rows;

/// Display-oriented gain samples. Each packed RGB8 channel encodes
/// the gain of the corresponding base channel, not a display colour.
#[derive(Debug)]
pub struct RgbGainMap {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    /// Alternate HDR headroom as a linear ratio to SDR reference white.
    pub headroom: f32,
}

/// Decode an ISO 21496-1 gain image with three parameter sets to RGB8.
/// Monochrome input repeats its luma sample in R, G and B.
pub fn decode_iso_gain_map_rgb(data: &[u8]) -> Result<RgbGainMap> {
    decode_iso_gain_map_rgb_with_threads(data, 1)
}

/// As [`decode_iso_gain_map_rgb`] with a grid worker budget of 1–64.
pub fn decode_iso_gain_map_rgb_with_threads(data: &[u8], threads: u32) -> Result<RgbGainMap> {
    decode(iso_item(&index(data, threads)?)?, threads)
}

pub(super) fn decode(item: heif_core::IsoGainMap<'_>, threads: u32) -> Result<RgbGainMap> {
    if item.metadata.channels != 3 {
        return Err(Unsupported("expected three ISO gain parameter sets"));
    }
    let pixels = gain_pixels::<3>(item.image, &item.orientation, threads, super::Luma::Mono)?;
    Ok(RgbGainMap {
        width: pixels.width,
        height: pixels.height,
        rgb: pixels.bytes,
        headroom: item.metadata.alternate_hdr_headroom.exp2() as f32,
    })
}

pub(super) fn compose(
    grid: heif_core::Grid<'_>,
    mut map: RgbGainMap,
    m: &IsoGainMapMetadata,
    threads: u32,
    display: super::Display,
) -> Result<HdrImage> {
    let layout = Transform::new(&grid.orientation);
    let size = layout.axes(grid.width as usize, grid.height as usize);
    let headroom = display.stops.exp2() as f32;
    if super::precise::needed(m) {
        Colour::validate(&map, m, size)?;
        let compositor =
            super::precise::Precise::new(&map.rgb, (map.width, map.height), size, m, display);
        return render_hdr(grid, threads, headroom, &compositor);
    }
    let compositor = Colour::new(&mut map, m, size, display)?;
    render_hdr(grid, threads, headroom, &compositor)
}

struct Curve {
    base: [f32; 256],
    factor: Vec<f32>,
    bias: f32,
}

struct Colour<'a> {
    rows: Rows<'a>,
    size: (usize, usize),
    curves: [Curve; 3],
    matrix: Option<super::display::Matrix>,
    shared_half: bool,
    scale: usize,
}

impl<'a> Colour<'a> {
    fn validate(map: &RgbGainMap, m: &IsoGainMapMetadata, size: (usize, usize)) -> Result<usize> {
        let w = map.width as usize;
        let h = map.height as usize;
        let scale = [1, 2, 4]
            .into_iter()
            .find(|&s| (s * w, s * h) == size)
            .ok_or(Unsupported("RGB gain map scale"))?;
        if !m.use_base_colour_space
            || m.channels != 3
            || m.base_hdr_headroom != 0.0
            || m.alternate_hdr_headroom <= 0.0
            || m.alternate_hdr_headroom > 7.0
            || m.gain_map_min.iter().any(|&v| v < -32.0)
            || m.gain_map_max.iter().any(|&v| v > 32.0)
        {
            return Err(Unsupported("RGB tone map parameters"));
        }
        Ok(scale)
    }

    fn new(
        map: &'a mut RgbGainMap,
        m: &IsoGainMapMetadata,
        size: (usize, usize),
        display: super::Display,
    ) -> Result<Self> {
        let scale = Self::validate(map, m, size)?;
        // Exact denominators of the two-dimensional interpolation. No
        // rounding to RGB8 between upsampling and the nonlinear gain.
        let last = match scale {
            1 => 255,
            2 => 4080,
            _ => 16320,
        };
        // Pad the half-size table to the full 12-bit index range. The
        // 15 unused slots repeat the endpoint; the denominator is unchanged.
        let entries = if scale == 2 { 4096 } else { last + 1 };
        let quant = 65535.0 / display.stops.exp2();
        let curves = std::array::from_fn(|c| {
            let low = m.gain_map_min[c];
            let delta = m.gain_map_max[c] - low;
            let inverse = 1.0 / m.gamma[c];
            Curve {
                base: Compositor::linear_table(m.base_offset[c]),
                factor: (0..entries)
                    .map(|v| {
                        let log_gain =
                            low + delta * (v.min(last) as f64 / last as f64).powf(inverse);
                        (log_gain.exp2() * quant) as f32
                    })
                    .collect(),
                bias: (0.5 - m.alternate_offset[c] * quant) as f32,
            }
        });
        Ok(Self {
            rows: Rows::new(&mut map.rgb, map.width as usize, map.height as usize, scale),
            size,
            shared_half: scale == 2 && shared_half(&curves),
            curves,
            matrix: display.matrix,
            scale,
        })
    }

    #[inline(always)]
    fn pixel(&self, out: &mut [u8], src: &[u8], indices: [usize; 3]) {
        if let Some(matrix) = self.matrix {
            let codes = std::array::from_fn(|c| {
                let curve = &self.curves[c];
                curve.base[src[c] as usize] * curve.factor[indices[c]] + (curve.bias - 0.5)
            });
            matrix.write(out, codes);
            return;
        }
        for c in 0..3 {
            let curve = &self.curves[c];
            let value = curve.base[src[c] as usize] * curve.factor[indices[c]] + curve.bias;
            out[2 * c..2 * c + 2].copy_from_slice(&(value as u16).to_le_bytes());
        }
    }

    fn scaled<const S: usize>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        let w = a.len() / 3;
        let d = 2 * S;
        // (p + .5) / S - .5 in units of 1/(2*S), clamped to the
        // first and last sample centres in the full, oriented map.
        let axis = |p: usize, n: usize| {
            let q = (2 * p + 1).saturating_sub(S).min((n - 1) * d);
            (q / d, (q / d + 1).min(n - 1), q % d)
        };
        let vertical = |i: usize| -> [usize; 3] {
            std::array::from_fn(|c| {
                (d - dy) * usize::from(a[3 * i + c]) + dy * usize::from(b[3 * i + c])
            })
        };
        let mix = |l: [usize; 3], r: [usize; 3], weight: usize| {
            std::array::from_fn(|c| (d - weight) * l[c] + weight * r[c])
        };
        if !flip && x % S == 0 && src.len() % (3 * S) == 0 {
            if S == 2 && self.matrix.is_none() {
                if self.shared_half {
                    self.pairs::<true>(a, b, dy, x, src, dst);
                } else {
                    self.pairs::<false>(a, b, dy, x, src, dst);
                }
                return;
            }
            let first = x / S;
            let mut left = vertical(first.saturating_sub(1));
            let mut mid = vertical(first);
            for (i, (out, rgb)) in dst
                .chunks_exact_mut(6 * S)
                .zip(src.chunks_exact(3 * S))
                .enumerate()
            {
                let right = vertical((first + i + 1).min(w - 1));
                for j in 0..S {
                    let p = 2 * j + 1;
                    let indices = if p < S {
                        mix(mid, left, S - p)
                    } else {
                        mix(mid, right, p - S)
                    };
                    self.pixel(&mut out[6 * j..6 * j + 6], &rgb[3 * j..3 * j + 3], indices);
                }
                left = mid;
                mid = right;
            }
        } else {
            for (i, out) in dst.chunks_exact_mut(6).enumerate() {
                let (l, r, dx) = axis(x + i, w);
                let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
                self.pixel(out, &src[at..at + 3], mix(vertical(l), vertical(r), dx));
            }
        }
    }
}

impl Compose for Colour<'_> {
    fn progressive(&self) -> bool {
        true
    }
    fn size(&self) -> (usize, usize) {
        self.size
    }
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        self.rows.with_pair(y, src.len() / 3, |a, b, dy| {
            let rows = (a, b, dy);
            #[cfg(any(
                target_arch = "x86_64",
                all(target_arch = "aarch64", target_endian = "little")
            ))]
            if let Some(matrix) = self.matrix.as_ref() {
                if self.vector_row(matrix, x, src, dst, flip, rows) {
                    return;
                }
            }
            self.scalar(x, src, dst, flip, rows);
        });
    }
}

impl Colour<'_> {
    fn scalar(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        match self.scale {
            2 => self.scaled::<2>(x, src, dst, flip, (a, b, dy)),
            4 => self.scaled::<4>(x, src, dst, flip, (a, b, dy)),
            _ => {
                let gain = &a[3 * x..3 * x + src.len()];
                for (i, (out, g)) in dst
                    .chunks_exact_mut(6)
                    .zip(gain.chunks_exact(3))
                    .enumerate()
                {
                    let at = if flip { src.len() - 3 * (i + 1) } else { 3 * i };
                    self.pixel(
                        out,
                        &src[at..at + 3],
                        [g[0] as usize, g[1] as usize, g[2] as usize],
                    );
                }
            }
        }
    }
}
