// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compatibility with libavif's integer linear-light gain map output.
//! Preserve each intermediate quantization, including the RGB10 base.
use super::{DecodeError, HdrRgbaImage, IsoGainMapMetadata, Result, Unsupported, index, iso_item};
use crate::{Format, alpha_grid, gain_scale, grid_format, iso_base, with_tile};
use heif_pixels::{Output, PlaneView, reserve_pixels};

/// Render a PQ AVIF like libavif's integer linear BT.2020 output, using
/// 1..=64 workers and a nonnegative display headroom in stops. The display
/// determines gain strength. The returned headroom is always 1: values
/// above SDR white clip to 65535. Alpha is straight or fully opaque.
/// For extended linear output use [`super::decode_iso_hdr_rgba_with_options`].
///
/// This profile accepts full-range PQ 4:4:4 10-bit (BT.709 or unspecified
/// primaries, BT.601 or unspecified matrix) and a full-range 4:2:0 8-bit
/// gain texture (matrix 2, 5 or 6, up to 16384 per axis) applied in
/// base primaries. Scale factors on each axis
/// must be between 1/2 and 8. The gain texture is scaled in YUV before
/// conversion to RGB8. Neither rendition may have an ICC profile. The
/// base cannot have a crop or orientation. Both headrooms are limited
/// to 7 stops. A legacy limited-range alpha plane is expanded first.
pub fn decode_iso_hdr_rgba_libavif(
    data: &[u8],
    threads: u32,
    display_headroom_stops: f64,
) -> Result<HdrRgbaImage> {
    let index = index(data, threads)?;
    let mut base = iso_base(&index)?;
    let item = iso_item(&index)?;
    if !item.orientation.is_empty()
        || !item.metadata.use_base_colour_space
        || base.icc_profile.is_some()
        || item.alternate_icc_profile.is_some()
        || !base.orientation.is_empty()
        || base.clean_aperture.is_some()
        || grid_format(&base)? != Format::I444p10
        || alpha_grid::premultiplied(&index)
    {
        return Err(Unsupported("libavif PQ gain map layout"));
    }
    let (width, height) = (base.width, base.height);
    let size = width
        .checked_mul(height)
        .filter(|&n| n != 0 && n <= heif_pixels::MAX_PIXELS)
        .ok_or(DecodeError::Limit)? as usize;
    let tables = Tables::new(&item.metadata, display_headroom_stops)?;
    let alpha = alpha_grid::coded_coverage(&index, &mut base, threads)?;
    let gain = gain_scale::scale(&gain_scale::decode(item.image, threads)?, width, height)?;
    let mut rgba16_le = reserve_pixels(8 * size)?;
    rgba16_le.resize(8 * size, 0);
    let cols = base.columns as usize;
    let stride = width as usize;
    let band = stride * (base.tiles[0].height.min(height) as usize) * 8;
    // Tile rows occupy disjoint parts of the destination. A single coded
    // picture can instead use dav1d's own thread pool.
    let workers = threads.min(base.rows) as usize;
    let per_job = (base.rows as usize).div_ceil(workers);
    let codec_threads = if base.tiles.len() == 1 { threads } else { 1 };
    let render = |job: usize, dest: &mut [u8]| -> Result<()> {
        let first = job * per_job;
        for (r, dst) in dest.chunks_mut(band).enumerate() {
            let row = first + r;
            let start = row * band / 8;
            for (col, tile) in base.tiles[row * cols..(row + 1) * cols].iter().enumerate() {
                with_tile(tile, codec_threads, None, |pic| {
                    let view = pic.view();
                    let nclx = base.color.unwrap_or_else(|| view.source_color());
                    if !nclx.full_range
                        || nclx.transfer != 16
                        || !matches!(nclx.primaries, 1 | 2)
                        || !matches!(nclx.matrix, 2 | 5 | 6)
                    {
                        return Err(Unsupported("libavif PQ base colour"));
                    }
                    let x = col * tile.width as usize;
                    let w = (stride - x).min(tile.width as usize);
                    for (y, line) in dst.chunks_exact_mut(8 * stride).enumerate() {
                        let out = &mut line[8 * x..8 * (x + w)];
                        let i = start + y * stride + x;
                        let src = [
                            plane(&view, 0, y)?,
                            plane(&view, 1, y)?,
                            plane(&view, 2, y)?,
                        ];
                        tables.row(src, &gain[3 * i..3 * (i + w)], alpha.as_ref(), i, out);
                    }
                    Ok(())
                })??;
            }
        }
        Ok(())
    };
    if workers == 1 {
        render(0, &mut rgba16_le)?;
    } else {
        std::thread::scope(|scope| -> Result<()> {
            let mut jobs = Vec::new();
            for (i, dst) in rgba16_le.chunks_mut(band * per_job).enumerate() {
                let render = &render;
                jobs.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || render(i, dst))
                        .map_err(|_| DecodeError::Limit)?,
                );
            }
            for job in jobs {
                job.join().map_err(|_| DecodeError::Codec)??;
            }
            Ok(())
        })?;
    }
    Ok(HdrRgbaImage {
        width,
        height,
        headroom: 1.,
        rgba16_le,
    })
}

fn plane<'a>(view: &PlaneView<'a>, c: usize, y: usize) -> Result<&'a [u8]> {
    view.row(c, y).ok_or(DecodeError::Invalid("PQ tile row"))
}

// BT.709 to BT.2020, D65. The libavif primaries table stores the
// chromaticities as float, then computes the conversion in double.
const TO_2020: [[f64; 3]; 3] = [
    [0.6274039013766274, 0.3292830160074917, 0.04331308261588074],
    [
        0.06909732209850665,
        0.9195403719153785,
        0.011362305986114849,
    ],
    [0.0163914413972081, 0.08801326116899824, 0.8955952974337941],
];

fn alpha16(code: u16, full_range: bool) -> u16 {
    let mut v = u32::from(code);
    if !full_range {
        // Reproduce avifLimitedToFullY at native precision, including
        // the intermediate rounding before expanding to 16 bits.
        v = ((v.clamp(64, 940) - 64) * 1023 + 438) / 876;
    }
    ((v * 65535 + 511) / 1023) as u16
}

struct Tables {
    light: [f32; 1024],
    factor: [[f32; 256]; 3],
    base: [f32; 3],
    alt: [f32; 3],
}

impl Tables {
    fn new(m: &IsoGainMapMetadata, stops: f64) -> Result<Self> {
        if stops < 0. || !(stops as f32).is_finite() {
            return Err(DecodeError::Invalid("display headroom"));
        }
        if m.base_hdr_headroom.max(m.alternate_hdr_headroom) > 7.
            || m.gain_map_min.iter().any(|&x| x < -32.)
            || m.gain_map_max.iter().any(|&x| x > 32.)
        {
            return Err(Unsupported("ISO tone map parameters"));
        }
        // Match libavif's float comparison before deciding whether
        // offsets apply. In particular, identical headrooms mean no gain.
        let b = m.base_hdr_headroom as f32;
        let a = m.alternate_hdr_headroom as f32;
        let weight = if a == b {
            0.
        } else {
            ((stops as f32 - b) / (a - b)).clamp(0., 1.).copysign(a - b)
        };
        let light = std::array::from_fn(|i| {
            let p = (i as f32 / 1023.).powf(1. / 78.84375);
            let t = (p - 0.8359375).max(0.) / (2413. / 128. - 18.6875 * p);
            t.powf(16384. / 2610.) * 10000. / 203.
        });
        let factor = std::array::from_fn(|c| {
            std::array::from_fn(|i| {
                let u = (i as f32 / 255.).powf(1. / m.gamma[c] as f32);
                let log = (1. - u) * m.gain_map_min[c] as f32 + u * m.gain_map_max[c] as f32;
                (log * weight).exp2()
            })
        });
        let offsets = |v: [f64; 3]| {
            if weight == 0. {
                [0.; 3]
            } else {
                v.map(|x| x as f32)
            }
        };
        Ok(Self {
            light,
            factor,
            base: offsets(m.base_offset),
            alt: offsets(m.alternate_offset),
        })
    }

    fn row(
        &self,
        src: [&[u8]; 3],
        gain: &[u8],
        alpha: Option<&Output>,
        start: usize,
        out: &mut [u8],
    ) {
        const KR: f32 = 0.299;
        const KB: f32 = 0.114;
        const KG: f32 = 1. - KR - KB;
        for (i, (dst, g)) in out
            .chunks_exact_mut(8)
            .zip(gain.chunks_exact(3))
            .enumerate()
        {
            let sample = |p: &[u8]| u16::from_ne_bytes([p[2 * i], p[2 * i + 1]]) as f32;
            let y = sample(src[0]) / 1023.;
            let u = (sample(src[1]) - 512.) / 1023.;
            let v = (sample(src[2]) - 512.) / 1023.;
            let rgb = [
                y + 2. * (1. - KR) * v,
                y - 2. * (KR * (1. - KR) * v + KB * (1. - KB) * u) / KG,
                y + 2. * (1. - KB) * u,
            ];
            let mut linear = [0.; 3];
            for c in 0..3 {
                let k = (rgb[c].clamp(0., 1.) * 1023. + 0.5) as usize;
                linear[c] = f64::from(
                    (self.light[k] + self.base[c]) * self.factor[c][g[c] as usize] - self.alt[c],
                );
            }
            for (pair, [r, g, b]) in dst.chunks_exact_mut(2).zip(TO_2020) {
                let x = (r * linear[0] + g * linear[1] + b * linear[2]) as f32;
                pair.copy_from_slice(&((x * 65535. + 0.5) as u16).to_le_bytes());
            }
            let a = alpha.map_or(u16::MAX, |a| {
                let j = 2 * (start + i);
                let code = u16::from_le_bytes([a.bytes[j], a.bytes[j + 1]]);
                alpha16(code, a.color.full_range)
            });
            dst[6..].copy_from_slice(&a.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reverse() -> IsoGainMapMetadata {
        IsoGainMapMetadata {
            base_hdr_headroom: 3.,
            alternate_hdr_headroom: 0.,
            use_base_colour_space: true,
            channels: 3,
            gain_map_min: [0.; 3],
            gain_map_max: [3.; 3],
            gamma: [1.; 3],
            base_offset: [0.125; 3],
            alternate_offset: [0.25; 3],
        }
    }

    #[test]
    fn gain_weight_and_offsets_follow_the_display() {
        let m = reverse();
        for stops in [-1., f64::NAN, f64::INFINITY] {
            assert!(Tables::new(&m, stops).is_err());
        }
        let t = Tables::new(&m, 1.).unwrap();
        assert_eq!(t.factor[0][0], 1.);
        assert_eq!(t.factor[1][255], 0.25);
        let base = Tables::new(&m, 4.).unwrap();
        assert_eq!(base.base, [0.; 3]);
        assert_eq!(base.alt, [0.; 3]);
        assert_eq!(base.factor[2][255], 1.);
    }

    #[test]
    fn headroom_comparison_uses_native_float_precision() {
        let mut m = reverse();
        m.base_hdr_headroom = 1.;
        assert_eq!(Tables::new(&m, 0.99999999).unwrap().base, [0.; 3]);
        m.alternate_hdr_headroom = 1.;
        assert_eq!(Tables::new(&m, 0.).unwrap().alt, [0.; 3]);
        m.alternate_hdr_headroom = 3.;
        assert_eq!(Tables::new(&m, 3.).unwrap().factor[1][255], 8.);
    }

    #[test]
    fn old_alpha_range_is_expanded_at_ten_bits_first() {
        assert_eq!(alpha16(0, false), 0);
        assert_eq!(alpha16(64, false), 0);
        assert_eq!(alpha16(502, false), alpha16(512, true));
        assert_eq!(alpha16(940, false), u16::MAX);
        assert_eq!(alpha16(1023, false), u16::MAX);
        for v in 0..=1023 {
            let full = (((i32::from(v) - 64) * 1023 + 438) / 876).clamp(0, 1023);
            assert_eq!(alpha16(v, false), alpha16(full as u16, true));
        }
    }

    #[test]
    fn pq_black_and_peak_clip_at_sdr_white_with_opaque_alpha() {
        let t = Tables::new(&reverse(), 3.).unwrap();
        let luma = [0u16, 1023].map(u16::to_ne_bytes).concat();
        let uv = 512u16.to_ne_bytes().repeat(2);
        let mut out = [0; 16];
        t.row([&luma, &uv, &uv], &[255; 6], None, 0, &mut out);
        assert_eq!(&out[..6], &[0; 6]);
        assert_eq!(&out[6..], &[255; 10]);
    }
}
