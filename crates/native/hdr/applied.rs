// SPDX-License-Identifier: LGPL-3.0-or-later
//! Linear-light ISO composition for fractional colour maps, decreasing
//! headroom and gain in alternate primaries. Only the gain raster and
//! final RGB16 image are frame sized.
use super::{
    Compose, GainMap, HdrImage, HdrPrimaries, Invalid, IsoGainMapMetadata, IsoHdrOptions, Result,
    RgbGainMap, Target, Transform, Unsupported, display::Matrix, grid, linear, rgb::rows::Rows,
    srgb_curves,
};
use heif_core::{Grid, IsoGainMap};

#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon;

type Transform3 = Option<[[f64; 3]; 3]>;
type Size = (usize, usize);

pub(super) struct Plan {
    size: Size,
    metadata: IsoGainMapMetadata,
    headroom: f64,
    weight: f64,
    base: [Vec<f64>; 3],
    depth: u8,
    hlg: bool,
    before: Transform3,
    after: Transform3,
}

fn budget(m: &IsoGainMapMetadata, requested: Option<f64>) -> Result<(f64, f64)> {
    let (b, a) = (m.base_hdr_headroom, m.alternate_hdr_headroom);
    let d = requested.unwrap_or(a);
    if !d.is_finite() || d < 0. {
        return Err(Invalid("display headroom"));
    }
    if b == a
        || (b > 0. && b < a)
        || b.max(a) > 7.
        || m.gain_map_min.iter().any(|&v| v < -32.)
        || m.gain_map_max.iter().any(|&v| v > 32.)
    {
        return Err(Unsupported("ISO tone map parameters"));
    }
    let stops = d.clamp(a.min(b), a.max(b));
    Ok((stops.exp2(), (stops - b) / (a - b).abs()))
}

// SMPTE ST 2084, relative to 203 cd/m² diffuse white.
pub(super) fn pq(code: f64) -> f64 {
    let p = code.powf(32. / 2523.);
    let v = (p - 3424. / 4096.).max(0.) / (2413. / 128. - (2392. / 128.) * p);
    v.powf(16384. / 2610.) * (10000. / 203.)
}

// BT.2100 inverse HLG OETF. The OOTF is applied to the RGB triplet
// in BT.2020 before conversion to the space used for gain application.
pub(super) fn hlg_scene(x: f64) -> f64 {
    if x <= 0.5 {
        x * x / 3.
    } else {
        (((x - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.
    }
}

// 1000 cd/m² reference display, system gamma 1.2, 203 cd/m² diffuse white.
// The darkest non-black 10-bit triplet has Y >= 0.0593/(3*1023²) > 2^-26.
// Split each octave into 32 intervals. With 0 <= t <= 1/32 the error of
// the degree-nine binomial expansion of (1+t)^0.2 is below 1.1e-17.
#[inline]
fn hlg_ootf(y: f64) -> f64 {
    const FIRST: usize = (1023 - 26) * 32;
    static ROOTS: std::sync::LazyLock<Vec<(f64, f64)>> = std::sync::LazyLock::new(|| {
        (FIRST..FIRST + 27 * 32)
            .map(|i| {
                let a = f64::from_bits((i as u64) << 47);
                (a.recip(), (1000. / 203.) * a.powf(0.2))
            })
            .collect()
    });
    if y == 0. {
        return 0.;
    }
    let (inverse, scale) = ROOTS[(y.to_bits() >> 47) as usize - FIRST];
    let t = y * inverse - 1.;
    let mut v = 0.0124693504;
    for c in [
        -0.014387712,
        0.01692672,
        -0.0204288,
        0.025536,
        -0.0336,
        0.048,
        -0.08,
        0.2,
        1.,
    ] {
        v = c + t * v;
    }
    scale * v
}

impl Plan {
    #[inline(always)]
    fn step(&self) -> usize {
        if self.depth == 10 { 6 } else { 3 }
    }

    #[inline(always)]
    fn lookup(&self, src: &[u8], off: usize, c: usize) -> f64 {
        let code = if self.depth == 10 {
            let k = off + 2 * c;
            u16::from_le_bytes([src[k], src[k + 1]]) as usize
        } else {
            src[off + c] as usize
        };
        self.base[c][code]
    }

    pub(super) fn new(
        grid: &Grid<'_>,
        item: &IsoGainMap<'_>,
        options: IsoHdrOptions,
    ) -> Result<Self> {
        let metadata = item.metadata;
        let (headroom, weight) = budget(&metadata, options.display_headroom_stops)?;
        let size =
            Transform::new(&grid.orientation).axes(grid.width as usize, grid.height as usize);
        if size
            .0
            .checked_mul(size.1)
            .is_none_or(|n| n == 0 || n > crate::MAX_PIXELS as usize)
        {
            return Err(crate::DecodeError::Limit);
        }
        let transfer = grid.color.map_or(2, |c| c.transfer);
        let depth = crate::grid_format(grid)?.bit_depth();
        let source = HdrPrimaries::from_grid(grid)?;
        let reverse = metadata.base_hdr_headroom > metadata.alternate_hdr_headroom;
        let levels = 1usize << depth;
        let shared = |v: Vec<f64>| [v.clone(), v.clone(), v];
        let base = match (grid.icc_profile, transfer, depth) {
            (Some(p), 2 | 13, 10) => super::icc::tables(p, depth)?,
            (Some(p), 2, 8) if !srgb_curves(p) => super::icc::tables(p, depth)?,
            (None, 16, 8 | 10) if reverse => shared(
                (0..levels)
                    .map(|i| pq(i as f64 / (levels - 1) as f64))
                    .collect(),
            ),
            (None, 18, 10) if reverse && source == HdrPrimaries::Bt2020 => {
                shared((0..levels).map(|i| hlg_scene(i as f64 / 1023.)).collect())
            }
            #[cfg(heif_av1)]
            (None, 13, 10) => shared(
                (0..levels)
                    .map(|i| super::linear_srgb(i as f64 / 1023.))
                    .collect(),
            ),
            (None, 13, 8) => shared((0..levels).map(linear).collect()),
            (Some(p), 2 | 13, 8) if srgb_curves(p) => shared((0..levels).map(linear).collect()),
            _ => return Err(Unsupported("HDR base transfer function")),
        };
        let mut space = if metadata.use_base_colour_space {
            source
        } else {
            HdrPrimaries::from_tmap(item)?
        };
        // A display showing the base needs neither offset nor a round
        // trip through the alternate colour space.
        if weight == 0. {
            space = source;
        }
        Ok(Self {
            size,
            metadata,
            headroom,
            weight,
            base,
            depth,
            hlg: transfer == 18,
            before: Matrix::between(source, space).map(|m| m.1),
            after: Matrix::between(space, options.output_primaries.unwrap_or(source)).map(|m| m.1),
        })
    }

    pub(super) fn rgb(self, grid: Grid<'_>, map: RgbGainMap, threads: u32) -> Result<HdrImage> {
        self.render::<3>(
            grid,
            threads,
            (map.width as usize, map.height as usize),
            map.rgb,
            false,
        )
    }
    #[cfg(heif_av1)]
    pub(super) fn rgb10(
        self,
        grid: Grid<'_>,
        map: super::Rgb10GainMap,
        threads: u32,
    ) -> Result<HdrImage> {
        self.render::<3>(
            grid,
            threads,
            (map.width as usize, map.height as usize),
            map.rgb10_le,
            true,
        )
    }
    pub(super) fn mono(self, grid: Grid<'_>, map: GainMap, threads: u32) -> Result<HdrImage> {
        self.render::<1>(
            grid,
            threads,
            (map.width as usize, map.height as usize),
            map.samples,
            false,
        )
    }
    fn render<const N: usize>(
        self,
        grid: Grid<'_>,
        threads: u32,
        map: Size,
        mut data: Vec<u8>,
        wide: bool,
    ) -> Result<HdrImage> {
        let headroom = self.headroom as f32;
        let compositor = Applied::<N>::new(self, map, &mut data, wide)?;
        let out = grid::render(grid, threads, None, Target::Hdr(&compositor))?;
        Ok(HdrImage {
            width: out.width,
            height: out.height,
            headroom,
            rgb16_le: out.bytes,
        })
    }
}

#[inline(always)]
fn convert(value: [f64; 3], matrix: &Transform3) -> [f64; 3] {
    match matrix {
        Some(rows) => rows.map(|[r, g, b]| r * value[0] + g * value[1] + b * value[2]),
        None => value,
    }
}

fn factor(p: &Plan, c: usize, x: f64) -> f64 {
    let m = &p.metadata;
    let f = if m.gamma[c] == 1. {
        x
    } else {
        x.powf(m.gamma[c].recip())
    };
    ((m.gain_map_min[c] + (m.gain_map_max[c] - m.gain_map_min[c]) * f) * p.weight).exp2()
}

#[derive(Clone, Copy)]
struct Column {
    left: usize,
    right: usize,
    frac: u64,
}

// Reduce both bilinear denominators exactly before vectorisation.
fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn column<const N: usize>(x: usize, w: usize, width: usize, divisor: usize) -> Column {
    let d = 2 * width as u64;
    let q = ((2 * x as u64 + 1) * w as u64)
        .saturating_sub(width as u64)
        .min((w - 1) as u64 * d);
    let i = (q / d) as usize;
    let frac = (q % d) / divisor as u64;
    Column {
        left: N * i,
        right: N * (i + 1).min(w - 1),
        frac,
    }
}

struct Applied<'a, const N: usize> {
    plan: Plan,
    rows: Rows<'a>,
    columns: Vec<Column>,
    width: usize,
    wide: bool,
    scale: usize,
    divisor_x: usize,
    divisor_y: usize,
    #[cfg(target_arch = "x86_64")]
    blocks: Vec<avx2::Block>,
    dx: u64,
    dy: u64,
    lut: [Vec<f64>; N],
    quant: f64,
}

impl<'a, const N: usize> Applied<'a, N> {
    fn new(plan: Plan, (w, h): Size, data: &'a mut [u8], wide: bool) -> Result<Self> {
        let (width, height) = plan.size;
        let scale = [1, 2, 4]
            .into_iter()
            .find(|s| (s * w, s * h) == plan.size)
            .unwrap_or(0);
        if wide && (N != 3 || scale != 1) {
            return Err(Unsupported("RGB10 gain map scale"));
        }
        if scale == 0
            && (N != 3
                || w > width * super::MAX_RGB_GAIN_RATIO
                || h > height * super::MAX_RGB_GAIN_RATIO
                // AVIF maps may have a different aspect ratio and grid.
                // Bound each axis separately. Row and column projections
                // already use independent, clamped pixel-centre coordinates.
                || if cfg!(heif_av1) {
                    8 * w < width || 8 * h < height
                } else {
                    4 * w < width || 4 * h < height
                        || w as u64 * height as u64 != h as u64 * width as u64
                })
        {
            return Err(Unsupported("RGB gain map scale"));
        }
        let (divisor_x, divisor_y) = if scale == 0 {
            (gcd(w, width), gcd(h, height))
        } else {
            (w, 1)
        };
        let (dx, dy, last) = match scale {
            0 => (
                2 * (width / divisor_x) as u64,
                2 * (height / divisor_y) as u64,
                16320,
            ),
            1 if wide => (2, 2, 1023),
            1 => (2, 2, 255),
            s => (2 * s as u64, 2 * s as u64, 255 * 4 * s * s),
        };
        let rows = Rows::scaled(data, N * w * if wide { 2 } else { 1 }, h, plan.size, scale);
        // Cap scratch storage for exceptionally wide images.
        let columns = if width <= 65536 {
            (0..width)
                .map(|x| column::<N>(x, w, width, divisor_x))
                .collect()
        } else {
            Vec::new()
        };
        let quant = 65535. / plan.headroom;
        let lut = std::array::from_fn(|c| {
            if scale == 0
                && (plan.metadata.gamma[c] != 1. || super::precise::needed(&plan.metadata))
            {
                return Vec::new();
            }
            (0..=last + 1)
                .map(|i| factor(&plan, c, i.min(last) as f64 / last as f64))
                .collect()
        });
        Ok(Self {
            plan,
            rows,
            divisor_x,
            divisor_y,
            #[cfg(target_arch = "x86_64")]
            blocks: if N == 3 && matches!(scale, 0 | 2) && dx <= 127 && dy <= 127 {
                avx2::blocks(&columns, dx, w * 3)
            } else {
                Vec::new()
            },
            columns,
            width: w,
            wide,
            scale,
            dx,
            dy,
            lut,
            quant,
        })
    }

    #[inline(always)]
    fn gain<const FRACTIONAL: bool>(&self, c: usize, sum: u64) -> f64 {
        let table = &self.lut[c];
        if !FRACTIONAL {
            return table[sum as usize];
        }
        let den = (self.dx * self.dy) as f64;
        if table.is_empty() {
            return factor(&self.plan, c, sum as f64 / (den * 255.));
        }
        // Interpolate factors only for unit gamma. Preserve the original
        // integer bilinear numerator up to this point (<= 1020*MAX_PIXELS).
        let pos = (sum * 64) as f64 / den;
        let i = pos as usize;
        table[i] + (table[i + 1] - table[i]) * (pos - i as f64)
    }

    #[inline(always)]
    fn blend<const FRACTIONAL: bool>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        (a, b, dy): (&[u8], &[u8], usize),
    ) {
        let p = &self.plan;
        let m = &p.metadata;
        let dy = dy as u64;
        for (j, out) in dst.chunks_exact_mut(6).enumerate() {
            let i = if flip {
                src.len() - p.step() * (j + 1)
            } else {
                p.step() * j
            };
            let mut base: [f64; 3] = std::array::from_fn(|c| p.lookup(src, i, c));
            if p.hlg {
                let gain = hlg_ootf(0.2627 * base[0] + 0.678 * base[1] + 0.0593 * base[2]);
                base = base.map(|v| v * gain);
            }
            let mut v = convert(base, &p.before);
            if p.weight != 0. {
                let col =
                    self.columns.get(x + j).copied().unwrap_or_else(|| {
                        column::<N>(x + j, self.width, p.size.0, self.divisor_x)
                    });
                let gains: [f64; N] = std::array::from_fn(|c| {
                    let l = col.left + c;
                    let r = col.right + c;
                    let mix = |row: &[u8]| {
                        (self.dx - col.frac) * u64::from(row[l]) + col.frac * u64::from(row[r])
                    };
                    let sum = if self.wide {
                        // Full-size RGB10 gain stores one little-endian
                        // word per channel. No RGB8 intermediate or scaling.
                        u64::from(u16::from_le_bytes([a[2 * l], a[2 * l + 1]]))
                    } else if self.scale == 1 {
                        u64::from(a[l])
                    } else {
                        (self.dy - dy) * mix(a) + dy * mix(b)
                    };
                    self.gain::<FRACTIONAL>(c, sum)
                });
                for c in 0..3 {
                    v[c] = (v[c] + m.base_offset[c]) * gains[if N == 1 { 0 } else { c }]
                        - m.alternate_offset[c];
                }
            }
            for (word, z) in out.chunks_exact_mut(2).zip(convert(v, &p.after)) {
                word.copy_from_slice(&((z * self.quant + 0.5) as u16).to_le_bytes());
            }
        }
    }
}
impl<const N: usize> Compose for Applied<'_, N> {
    fn size(&self) -> Size {
        self.plan.size
    }
    fn base_depth(&self) -> u8 {
        self.plan.depth
    }
    fn progressive(&self) -> bool {
        true
    }
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        self.rows.with_pair(y, dst.len() / 6, |a, b, dy| {
            let pair = (a, b, dy / self.divisor_y);
            if self.scale == 0 {
                self.span::<true>(x, src, dst, flip, pair)
            } else {
                self.span::<false>(x, src, dst, flip, pair)
            }
        })
    }
}

impl<const N: usize> Applied<'_, N> {
    fn span<const FRAC: bool>(
        &self,
        x: usize,
        src: &[u8],
        dst: &mut [u8],
        flip: bool,
        pair: (&[u8], &[u8], usize),
    ) {
        let n = dst.len() / 6;
        let step = self.plan.step();
        assert_eq!(src.len(), n * step);
        let mut end = 0;
        if N == 3
            // The vector shuffles assume that successive base pixels
            // advance by at most one gain texel. Downsample in scalar code.
            && self.width <= self.plan.size.0
            && !flip
            && n >= 8
            && self.plan.weight != 0.
            && matches!(self.scale, 0 | 2)
            && self.columns.len() >= x + n
            && self.lut.iter().all(|v| !v.is_empty())
            && self.dx * self.dy * 255 <= i32::MAX as u64
        {
            assert_eq!(dst.len(), n * 6);
            assert_eq!(pair.0.len(), self.width * N);
            assert_eq!(pair.1.len(), pair.0.len());
            assert!((pair.2 as u64) < self.dy);
            #[cfg(target_arch = "x86_64")]
            if x % 8 == 0 && x / 8 < self.blocks.len() && is_x86_feature_detected!("avx2") {
                end = 8 * (n / 8).min(self.blocks.len() - x / 8);
                // SAFETY: complete 8-pixel blocks. The precomputed shuffles
                // stay within each row. Both input and output are bounded above.
                unsafe {
                    self.avx2::<FRAC>(x, &src[..end * step], &mut dst[..end * 6], pair);
                }
            }
            #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
            if std::arch::is_aarch64_feature_detected!("neon") {
                end = n & !7;
                // SAFETY: complete 8-pixel blocks, valid LUTs and columns,
                // nonnegative weights with weighted sums fitting signed i32.
                unsafe {
                    self.neon::<FRAC>(x, &src[..end * step], &mut dst[..end * 6], pair);
                }
            }
        }
        if end < n {
            self.blend::<FRAC>(x + end, &src[end * step..], &mut dst[end * 6..], flip, pair);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlg_reference_white_and_fifth_root() {
        assert_eq!(hlg_ootf(0.), 0.);
        assert!(hlg_scene(511. / 1023.) < hlg_scene(512. / 1023.));
        let white = hlg_scene(0.75);
        assert!((white * hlg_ootf(white) * 203. - 203.).abs() < 0.25);
        for i in 0..=27 * 1024 {
            let y = (i as f64 / 1024. - 26.).exp2().min(hlg_scene(1.));
            let reference = (1000. / 203.) * y.powf(0.2);
            assert!((hlg_ootf(y) / reference - 1.).abs() < 1e-15);
        }
    }
}
