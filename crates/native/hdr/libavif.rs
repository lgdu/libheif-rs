// SPDX-License-Identifier: LGPL-3.0-or-later
//! Compatibility with libavif's integer linear-light gain map output.
//! Preserve each intermediate quantization, including the RGB10 base.
use super::{
    DecodeError, HdrRgbaImage, IsoGainMapMetadata, Result, Unsupported, alpha, index, iso_item,
};
use crate::{Format, alpha_grid, gain_scale, grid, grid_format, iso_base, with_tile};
use heif_pixels::{Output, PlaneView, reserve_pixels, unpremultiply_sample};

/// How to assemble grid inputs for the integer PQ renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AvifTileTransforms {
    /// Apply each child's ordered clap, irot and imir before assembly.
    #[default]
    Apply,
    /// Match libavif 5fe987bb's grid decoder by using the coded tile
    /// rasters. This can expose normally cropped margins. Only choose it
    /// to reproduce an existing libavif rendering.
    Stored,
}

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
/// base and gain canvases cannot have a crop or orientation. Individual
/// tiles may be transformed before assembly if the resulting sampling
/// remains 4:4:4 and 4:2:0 respectively. Both headrooms are limited
/// to 7 stops. A legacy limited-range alpha plane is expanded first.
/// A `prem` base is unassociated at RGB10 before PQ linearisation using
/// native alpha precision. Like libavif, zero associated coverage clears
/// the base colour before gain offsets. A nonzero offset can thus leave
/// hidden RGB in the returned straight pixels. Alpha uses float rounding.
pub fn decode_iso_hdr_rgba_libavif(
    data: &[u8],
    threads: u32,
    display_headroom_stops: f64,
) -> Result<HdrRgbaImage> {
    decode_iso_hdr_rgba_libavif_with_tiles(
        data,
        threads,
        display_headroom_stops,
        AvifTileTransforms::Apply,
    )
}

/// Like [decode_iso_hdr_rgba_libavif], with explicit grid tile handling
/// for the base, alpha and gain rasters. The parent properties and all
/// normal layout checks are retained, including grid coverage.
pub fn decode_iso_hdr_rgba_libavif_with_tiles(
    data: &[u8],
    threads: u32,
    display_headroom_stops: f64,
    tiles: AvifTileTransforms,
) -> Result<HdrRgbaImage> {
    let index = index(data, threads)?;
    let mut base = iso_base(&index)?;
    let mut item = iso_item(&index)?;
    if !item.orientation.is_empty()
        || !item.metadata.use_base_colour_space
        || base.icc_profile.is_some()
        || item.alternate_icc_profile.is_some()
        || !base.orientation.is_empty()
        || base.clean_aperture.is_some()
        || grid_format(&base)? != Format::I444p10
    {
        return Err(Unsupported("libavif PQ gain map layout"));
    }
    let stored = tiles == AvifTileTransforms::Stored;
    if stored {
        base.ignore_tile_transformations()
            .map_err(DecodeError::Container)?;
        if let heif_core::PrimaryImage::Grid(gain) = &mut item.image {
            gain.ignore_tile_transformations()
                .map_err(DecodeError::Container)?;
        }
    }
    let (width, height) = (base.width, base.height);
    let (tw, th) = base.tile_dimensions().map_err(DecodeError::Container)?;
    let size = width
        .checked_mul(height)
        .filter(|&n| n != 0 && n <= heif_pixels::MAX_PIXELS)
        .ok_or(DecodeError::Limit)? as usize;
    let tables = Tables::new(&item.metadata, display_headroom_stops)?;
    let alpha = alpha_grid::coded_coverage(&index, &mut base, threads, stored)?;
    let premultiplied = alpha_grid::premultiplied(&index);
    if premultiplied && alpha.is_none() {
        return Err(DecodeError::Invalid("missing prem alpha"));
    }
    let gain = gain_scale::scale(&gain_scale::decode(item.image, threads)?, width, height)?;
    let mut rgba16_le = reserve_pixels(8 * size)?;
    rgba16_le.resize(8 * size, 0);
    let cols = base.columns as usize;
    let stride = width as usize;
    let band = stride * (th.min(height) as usize) * 8;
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
                let mut compose = |view: PlaneView<'_>| -> Result<()> {
                    if (view.width(), view.height(), view.format()) != (tw, th, Format::I444p10) {
                        return Err(DecodeError::Invalid("PQ tile layout"));
                    }
                    let nclx = base.color.unwrap_or_else(|| view.source_color());
                    if !nclx.full_range
                        || nclx.transfer != 16
                        || !matches!(nclx.primaries, 1 | 2)
                        || !matches!(nclx.matrix, 2 | 5 | 6)
                    {
                        return Err(Unsupported("libavif PQ base colour"));
                    }
                    let x = col * tw as usize;
                    let w = (stride - x).min(tw as usize);
                    for (y, line) in dst.chunks_exact_mut(8 * stride).enumerate() {
                        let out = &mut line[8 * x..8 * (x + w)];
                        let i = start + y * stride + x;
                        let src = [
                            plane(&view, 0, y)?,
                            plane(&view, 1, y)?,
                            plane(&view, 2, y)?,
                        ];
                        tables.row(
                            src,
                            &gain[3 * i..3 * (i + w)],
                            alpha.as_ref(),
                            premultiplied,
                            i,
                            out,
                        );
                    }
                    Ok(())
                };
                if tile.has_transform {
                    // Keep only the transformed tile in this worker. The
                    // parent grid can be much larger than the live surface.
                    let image = grid::planar::child(&base, row * cols + col, None)?;
                    compose(grid::chroma::Native::new(image).view())?;
                } else {
                    with_tile(tile, codec_threads, None, |pic| compose(pic.view()))??;
                }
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

// Reproduce avifLimitedToFullY at native precision before expanding
// coverage or unassociating colour.
pub(crate) fn full_alpha(code: u16, depth: u8, full_range: bool) -> u16 {
    if full_range {
        return code;
    }
    let min = 16u32 << (depth - 8);
    let max = 235u32 << (depth - 8);
    let v = u32::from(code).clamp(min, max) - min;
    ((v * ((1 << depth) - 1) + (max - min) / 2) / (max - min)) as u16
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
        premultiplied: bool,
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
            let (a, depth) = alpha.map_or((1023, 10), |plane| {
                let depth = plane.format.bit_depth();
                let code = alpha::sample(plane, start + i);
                (full_alpha(code, depth, plane.color.full_range), depth)
            });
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
                let k = (rgb[c].clamp(0., 1.) * 1023. + 0.5) as u16;
                let k = if premultiplied {
                    unpremultiply_sample(k, a, 1023, (1 << depth) - 1)
                } else {
                    k
                };
                linear[c] = f64::from(
                    (self.light[k as usize] + self.base[c]) * self.factor[c][g[c] as usize]
                        - self.alt[c],
                );
            }
            for (pair, [r, g, b]) in dst.chunks_exact_mut(2).zip(TO_2020) {
                let x = (r * linear[0] + g * linear[1] + b * linear[2]) as f32;
                pair.copy_from_slice(&((x * 65535. + 0.5) as u16).to_le_bytes());
            }
            // Native libavif stores coverage in float between RGBA10 and
            // RGBA16. For example, code 820 rounds up to 52531 here.
            let coverage = f32::from(a) / f32::from((1u16 << depth) - 1);
            let a16 = (coverage * 65535. + 0.5) as u16;
            dst[6..].copy_from_slice(&a16.to_le_bytes());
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
    fn old_alpha_range_is_expanded_at_native_depth_first() {
        for depth in [8, 10, 12] {
            let shift = depth - 8;
            let max = (1 << depth) - 1;
            assert_eq!(full_alpha(16 << shift, depth, false), 0);
            assert_eq!(full_alpha(235 << shift, depth, false), max);
            assert_eq!(full_alpha(max, depth, true), max);
        }
        let alpha16 = |code, full| alpha::expand(full_alpha(code, 10, full), 10);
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
    fn pq_unassociation_uses_the_mask_precision_before_table_lookup() {
        let tables = Tables::new(&reverse(), 3.).unwrap();
        let y = 117u16.to_ne_bytes();
        let uv = 512u16.to_ne_bytes();
        for (format, code) in [
            (Format::I400, 129u16),
            (Format::I400p10, 501),
            (Format::I400p12, 1893),
        ] {
            let depth = format.bit_depth();
            for full_range in [true, false] {
                let alpha = Output {
                    width: 1,
                    height: 1,
                    bytes: code.to_le_bytes()[..format.bytes_per_sample()].to_vec(),
                    color: heif_core::Nclx {
                        primaries: 2,
                        transfer: 2,
                        matrix: 2,
                        full_range,
                    },
                    format,
                };
                let mut actual = [0; 8];
                tables.row([&y, &uv, &uv], &[0; 3], Some(&alpha), true, 0, &mut actual);
                let max = f64::from((1u16 << depth) - 1);
                let a = if full_range {
                    f64::from(code)
                } else {
                    ((f64::from(code) / f64::from(1u16 << (depth - 8)) - 16.) * max / 219.).round()
                };
                let straight = ((117. * max / a).round() as u16).to_ne_bytes();
                let mut expected = [0; 8];
                tables.row(
                    [&straight, &uv, &uv],
                    &[0; 3],
                    None,
                    false,
                    0,
                    &mut expected,
                );
                expected[6..].copy_from_slice(&((65535. * a / max).round() as u16).to_le_bytes());
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn pq_black_and_peak_clip_at_sdr_white_with_opaque_alpha() {
        let t = Tables::new(&reverse(), 3.).unwrap();
        let luma = [0u16, 1023].map(u16::to_ne_bytes).concat();
        let uv = 512u16.to_ne_bytes().repeat(2);
        let mut out = [0; 16];
        t.row([&luma, &uv, &uv], &[255; 6], None, false, 0, &mut out);
        assert_eq!(&out[..6], &[0; 6]);
        assert_eq!(&out[6..], &[255; 10]);
    }
}
