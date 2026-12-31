// SPDX-License-Identifier: LGPL-3.0-or-later
//! Linear-light ISO composition for fractional colour maps, decreasing
//! headroom and gain in alternate primaries. Grids with child transforms
//! or an aperture also need an intermediate planar canvas.
use super::{
    Base, Compose, GainMap, HdrImage, Invalid, IsoGainMapMetadata, IsoHdrOptions, Result,
    RgbGainMap, RgbPrimaries, Unsupported, display::Matrix, linear, rgb::rows::Rows, srgb_curves,
};
use heif_core::IsoGainMap;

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
        raster: &Base<'_>,
        item: &IsoGainMap<'_, impl Sized>,
        options: IsoHdrOptions,
    ) -> Result<Self> {
        let metadata = item.metadata;
        let (headroom, weight) = budget(&metadata, options.display_headroom_stops)?;
        let size = raster.size()?;
        if size
            .0
            .checked_mul(size.1)
            .is_none_or(|n| n == 0 || n > crate::MAX_PIXELS as usize)
        {
            return Err(crate::DecodeError::Limit);
        }
        let transfer = raster.color.map_or(2, |c| c.transfer);
        let depth = raster.depth()?;
        let source = RgbPrimaries::for_base(raster.color, raster.icc_profile)?;
        let reverse = metadata.base_hdr_headroom > metadata.alternate_hdr_headroom;
        let levels = 1usize << depth;
        let shared = |v: Vec<f64>| [v.clone(), v.clone(), v];
        let base = match (raster.icc_profile, transfer, depth) {
            (Some(p), 2 | 13, 10) => super::icc::tables(p, depth)?,
            (Some(p), 2, 8) if !srgb_curves(p) => super::icc::tables(p, depth)?,
            (None, 16, 8 | 10) if reverse => shared(
                (0..levels)
                    .map(|i| pq(i as f64 / (levels - 1) as f64))
                    .collect(),
            ),
            (None, 17, 8 | 10) if source == RgbPrimaries::DCI_P3 => shared(
                (0..levels)
                    .map(|i| super::display::st428(i as f64 / (levels - 1) as f64))
                    .collect(),
            ),
            (None, 18, 10) if reverse && source == RgbPrimaries::BT2020 => {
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
            RgbPrimaries::from_tmap(item)?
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
            after: Matrix::between(
                space,
                options.output_primaries.map_or(source, RgbPrimaries::from),
            )
            .map(|m| m.1),
        })
    }

    pub(super) fn rgb(self, base: Base<'_>, map: RgbGainMap) -> Result<HdrImage> {
        self.render::<3>(
            base,
            (map.width as usize, map.height as usize),
            map.rgb,
            false,
        )
    }
    pub(super) fn rgb10(self, base: Base<'_>, map: super::Rgb10GainMap) -> Result<HdrImage> {
        self.render::<3>(
            base,
            (map.width as usize, map.height as usize),
            map.rgb10_le,
            true,
        )
    }
    pub(super) fn mono(self, base: Base<'_>, map: GainMap) -> Result<HdrImage> {
        self.render::<1>(
            base,
            (map.width as usize, map.height as usize),
            map.samples,
            false,
        )
    }
    fn render<const N: usize>(
        self,
        base: Base<'_>,
        map: Size,
        mut data: Vec<u8>,
        wide: bool,
    ) -> Result<HdrImage> {
        let headroom = self.headroom as f32;
        let compositor = Applied::<N>::new(self, map, &mut data, wide)?;
        base.render(headroom, &compositor)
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
    // Small integer inverse gammas are common on multichannel AVIF
    // textures. Evaluate them without a transcendental call per tap.
    let f = match m.gamma[c].recip() {
        1. => x,
        2. if cfg!(heif_av1) => x * x,
        3. if cfg!(heif_av1) => x * x * x,
        gamma => x.powf(gamma),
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
    fractional: bool,
    dx: u64,
    dy: u64,
    lut: [Vec<f64>; N],
    log_step: [f64; N],
    quant: f64,
}

impl<'a, const N: usize> Applied<'a, N> {
    fn new(plan: Plan, (w, h): Size, data: &'a mut [u8], wide: bool) -> Result<Self> {
        let (width, height) = plan.size;
        let scale = [1, 2, 4]
            .into_iter()
            .find(|s| (s * w, s * h) == plan.size)
            .unwrap_or(0);
        if wide && N != 3 {
            return Err(Unsupported("RGB10 gain map channels"));
        }
        let codec = if cfg!(heif_av1) { *b"av01" } else { *b"hvc1" };
        if scale == 0
            && (N != 3
                || !plan.metadata.supports_dimensions(
                    codec,
                    (width as u32, height as u32),
                    (w as u32, h as u32),
                ))
        {
            return Err(Unsupported("RGB gain map scale"));
        }
        let (divisor_x, divisor_y) = if scale == 0 {
            (gcd(w, width), gcd(h, height))
        } else {
            (w, 1)
        };
        let max = if wide { 1023 } else { 255 };
        let (dx, dy, last) = match scale {
            0 => (
                2 * (width / divisor_x) as u64,
                2 * (height / divisor_y) as u64,
                16320,
            ),
            1 => (2, 2, max),
            s => (2 * s as u64, 2 * s as u64, max * 4 * s * s),
        };
        // If the reduced denominator divides 64, every unit-gamma
        // lookup already lands on an exact table entry. A compact table
        // indexed by the integer numerator is also exact for nonlinear
        // channels, which would otherwise evaluate powf per pixel.
        // At 10 bits keep at most 1023 * 16 + 2 entries per channel.
        // Larger denominators use the full integer numerator directly.
        let compact = scale == 0
            && if wide {
                dx * dy <= 16
            } else {
                cfg!(heif_av1)
                    && dx * dy <= 64
                    && (64 % (dx * dy) == 0
                        || super::precise::needed(&plan.metadata)
                        || plan.metadata.gamma.iter().all(|g| *g != 1.))
            };
        let fractional = scale == 0 && !compact || wide && scale == 4;
        let last = if compact {
            max * (dx * dy) as usize
        } else {
            last
        };
        let rows = Rows::scaled(data, N * w * if wide { 2 } else { 1 }, h, plan.size, scale);
        // Cap scratch storage for exceptionally wide images.
        let columns = if width <= 65536 && scale != 1 {
            (0..width)
                .map(|x| column::<N>(x, w, width, divisor_x))
                .collect()
        } else {
            Vec::new()
        };
        let quant = 65535. / plan.headroom;
        let lut = std::array::from_fn(|c| {
            if fractional
                && (wide || plan.metadata.gamma[c] != 1. || super::precise::needed(&plan.metadata))
            {
                return Vec::new();
            }
            (0..=last + 1)
                .map(|i| factor(&plan, c, i.min(last) as f64 / last as f64))
                .collect()
        });
        let log_step = std::array::from_fn(|c| {
            let m = &plan.metadata;
            (m.gain_map_max[c] - m.gain_map_min[c])
                * plan.weight
                * (std::f64::consts::LN_2 / 16320.)
        });
        Ok(Self {
            plan,
            rows,
            divisor_x,
            divisor_y,
            #[cfg(target_arch = "x86_64")]
            blocks: if !wide && N == 3 && matches!(scale, 0 | 2) && dx <= 127 && dy <= 127 {
                avx2::blocks(&columns, dx, w * 3)
            } else {
                Vec::new()
            },
            columns,
            width: w,
            wide,
            scale,
            fractional,
            dx,
            dy,
            lut,
            log_step,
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
            let max = if self.wide { 1023. } else { 255. };
            return factor(&self.plan, c, sum as f64 / (den * max));
        }
        // Interpolate codes, not exposure factors. For gamma 1, the
        // remaining log gain in one 1/64-code interval is at most
        // 64 * ln(2) / 16320. Exp through order four has error < 1.3e-15.
        // Use the same polynomial and operation order in AVX2 and NEON.
        let pos = (sum * 64) as f64 / den;
        let i = pos as usize;
        let r = self.log_step[c] * (pos - i as f64);
        let exp = 1. + r * (1. + r * (0.5 + r * (1. / 6. + r * (1. / 24.))));
        table[i] * exp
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
        // Repeated numerators are common on smooth enlarged maps. Reuse
        // only bit-identical factors, with a bounded cache per channel.
        let mut recent = [[(u64::MAX, 0.); 128]; N];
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
                let col = if self.scale == 1 {
                    let left = N * (x + j);
                    Column {
                        left,
                        right: left,
                        frac: 0,
                    }
                } else {
                    self.columns
                        .get(x + j)
                        .copied()
                        .unwrap_or_else(|| column::<N>(x + j, self.width, p.size.0, self.divisor_x))
                };
                let gains: [f64; N] = std::array::from_fn(|c| {
                    let l = col.left + c;
                    let r = col.right + c;
                    let sample = |row: &[u8], pos: usize| {
                        if self.wide {
                            u64::from(u16::from_le_bytes([row[2 * pos], row[2 * pos + 1]]))
                        } else {
                            u64::from(row[pos])
                        }
                    };
                    let sum = if self.scale == 1 {
                        sample(a, l)
                    } else {
                        // Unrounded pixel-centre interpolation. The numerator
                        // is bounded by 4 * MAX_PIXELS * 1023 in either depth.
                        let mix = |row: &[u8]| {
                            (self.dx - col.frac) * sample(row, l) + col.frac * sample(row, r)
                        };
                        (self.dy - dy) * mix(a) + dy * mix(b)
                    };
                    if (cfg!(heif_av1) || self.wide) && FRACTIONAL && self.lut[c].is_empty() {
                        // High bits of the multiplicative hash spread out
                        // even numerators. A collision simply replaces a slot.
                        let index = sum.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 57;
                        let entry = &mut recent[c][index as usize];
                        if entry.0 != sum {
                            *entry = (sum, self.gain::<true>(c, sum));
                        }
                        entry.1
                    } else {
                        self.gain::<FRACTIONAL>(c, sum)
                    }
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
        self.rows.progressive()
    }
    fn row(&self, x: usize, y: usize, src: &[u8], dst: &mut [u8], flip: bool) {
        self.rows.with_pair(y, dst.len() / 6, |a, b, dy| {
            let pair = (a, b, dy / self.divisor_y);
            if self.fractional {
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
        #[allow(unused_mut)] // Only the SIMD paths advance the scalar starting position.
        let mut end = 0;
        let direct = (cfg!(heif_av1) || self.wide) && self.scale == 1 && x + n <= self.width;
        // The bilinear shuffles can advance by at most one gain texel.
        let filtered = !self.wide
            && self.width <= self.plan.size.0
            && matches!(self.scale, 0 | 2)
            && self.columns.len() >= x + n
            && self.dx * self.dy * 255 <= i32::MAX as u64;
        if N == 3
            && !flip
            && n >= 8
            && self.plan.weight != 0.
            && (direct || filtered)
            && self.lut.iter().all(|v| !v.is_empty())
        {
            assert_eq!(dst.len(), n * 6);
            assert_eq!(pair.0.len(), self.width * N * if self.wide { 2 } else { 1 });
            assert_eq!(pair.1.len(), pair.0.len());
            assert!((pair.2 as u64) < self.dy);
            let limit = if direct {
                if self.wide { 1024 } else { 256 }
            } else if FRAC {
                16322
            } else {
                (255 * self.dx * self.dy + 1) as usize
            };
            assert!(self.lut.iter().all(|v| v.len() >= limit));
            #[cfg(target_arch = "x86_64")]
            if (direct || (x % 8 == 0 && x / 8 < self.blocks.len()))
                && is_x86_feature_detected!("avx2")
            {
                end = if direct {
                    n & !7
                } else {
                    8 * (n / 8).min(self.blocks.len() - x / 8)
                };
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

    #[cfg(heif_av1)]
    fn test_plan(size: Size, depth: u8) -> Plan {
        let metadata = IsoGainMapMetadata {
            base_hdr_headroom: 1.,
            alternate_hdr_headroom: 0.,
            use_base_colour_space: false,
            channels: 3,
            gain_map_min: [-1., 0., -0.25],
            gain_map_max: [3., 2., 4.5],
            gamma: [1., 0.5, 1.5],
            base_offset: [0., 0.01, 0.02],
            alternate_offset: [0., 0.02, 0.04],
        };
        let matrix = Some([[1.1, -0.1, 0.], [0.25, 0.5, 0.25], [-0.15, 0., 1.15]]);
        Plan {
            size,
            metadata,
            headroom: 1.,
            weight: -1.,
            base: std::array::from_fn(|_| {
                (0..1 << depth)
                    .map(|i| (i as f64 / ((1 << depth) - 1) as f64).powi(2))
                    .collect()
            }),
            depth,
            hlg: false,
            before: matrix,
            after: matrix,
        }
    }

    #[cfg(heif_av1)]
    #[test]
    fn small_integer_inverse_gamma_matches_reference() {
        let mut plan = test_plan((32, 32), 10);
        plan.metadata.gamma = [1., 0.5, 1. / 3.];
        let m = &plan.metadata;
        for i in 0..=4080 {
            let x = i as f64 / 4080.;
            for c in 0..3 {
                let log = m.gain_map_min[c]
                    + (m.gain_map_max[c] - m.gain_map_min[c]) * x.powf(1. / m.gamma[c]);
                let expected = (log * plan.weight).exp2();
                assert!((factor(&plan, c, x) / expected - 1.).abs() < 2e-15);
            }
        }
    }

    #[cfg(heif_av1)]
    #[test]
    fn exact_gain_tables_match_scalar_and_vector_spans() {
        let samples = |n: usize, wide: bool| {
            let mut out = Vec::new();
            for i in 0..3 * n {
                if wide {
                    out.extend_from_slice(&((i * 97 % 1024) as u16).to_le_bytes());
                } else {
                    out.push((i * 97) as u8);
                }
            }
            out
        };
        // Non-integral sampling in both dimensions, including a vector
        // prefix and a scalar tail. Check unit-gamma factors at the edges
        // of the permitted range against the unquantized exponent.
        for weight in [-1., 0.375] {
            let mut plan = test_plan((108, 114), 10);
            plan.weight = weight;
            plan.metadata.gamma = [1.; 3];
            plan.metadata.gain_map_min = [-32., -0.25, 0.];
            plan.metadata.gain_map_max = [7., 4.5, 2.];
            let mut data = samples(48 * 78, false);
            let op = Applied::<3>::new(plan, (48, 78), &mut data, false).unwrap();
            assert!(op.fractional);
            let max = op.dx * op.dy * 255;
            for c in 0..3 {
                for sum in (0..max).step_by(17).chain([max]) {
                    let exact = factor(&op.plan, c, sum as f64 / max as f64);
                    assert!((op.gain::<true>(c, sum) / exact - 1.).abs() < 2e-14);
                }
            }
            let src = samples(108, true);
            let mut expected = vec![0; 108 * 6];
            let mut actual = expected.clone();
            for y in [0, 19, 80, 113] {
                op.rows.with_pair(y, 0, |a, b, dy| {
                    let pair = (a, b, dy / op.divisor_y);
                    op.blend::<true>(0, &src, &mut expected, false, pair);
                    op.span::<true>(0, &src, &mut actual, false, pair);
                });
                assert_eq!(expected, actual);
            }
        }
        for (width, height) in [(40, 4), (80, 8), (30, 3), (60, 6)] {
            for (depth, wide) in [(8, false), (10, false), (8, true), (10, true)] {
                if wide && width != 40 {
                    continue;
                }
                let plan = test_plan((40, 4), depth);
                let mut data = samples(width * height, wide);
                let applied = Applied::<3>::new(plan, (width, height), &mut data, wide).unwrap();
                assert!(!applied.fractional);
                for c in 0..3 {
                    let max = applied.lut[c].len() - 2;
                    for sum in 0..=max {
                        assert_eq!(
                            applied.gain::<false>(c, sum as u64),
                            factor(&applied.plan, c, sum as f64 / max as f64)
                        );
                    }
                }
                for (x, n) in [(0, 40), (3, 37), (8, 27)] {
                    let src = samples(n, depth == 10);
                    let mut expected = vec![0; n * 6];
                    let mut actual = expected.clone();
                    applied.rows.with_pair(2, 0, |a, b, dy| {
                        let pair = (a, b, dy / applied.divisor_y);
                        applied.blend::<false>(x, &src, &mut expected, false, pair);
                        applied.span::<false>(x, &src, &mut actual, false, pair);
                    });
                    assert_eq!(expected, actual);
                }
            }
        }
    }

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
