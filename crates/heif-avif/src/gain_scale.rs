// SPDX-License-Identifier: LGPL-3.0-or-later
//! Optional libavif-style gain texture for full-range 8-bit YUV 4:2:0.
//! Reference: AOMediaCodec/libavif at 5fe987bb, src/{scale,reformat}.c and
//! third_party/libyuv/source/scale{,_common}.c. The quantization between
//! YUV scaling and centered chroma upsampling matters to the HDR result.

use crate::{DecodeError, grid_format, with_coded, with_tile};
use heif_core::{Nclx, PrimaryImage};
use heif_pixels::{Format, PlanarImage, PlanarInfo, PlaneView, reserve_pixels};

// Limit the 16.16 coordinate domain before a map canvas can be allocated.
const MAX_SOURCE_DIMENSION: u32 = 16384;

// The map contains gain codes. Use the YUV range and matrix to unpack them
// without applying an ICC transform or a display transfer function.
// Unlike the default libheif conversion, the libavif gain image
// retains its container nclx, including the unspecified 2/2/2 values.
fn signal(color: Option<Nclx>) -> Nclx {
    color.unwrap_or(Nclx {
        primaries: 2,
        transfer: 2,
        matrix: 2,
        full_range: true,
    })
}

fn check_format(format: Format, color: Nclx) -> Result<(), DecodeError> {
    if format != Format::I420 || !color.full_range || !matches!(color.matrix, 2 | 5 | 6) {
        return Err(DecodeError::Unsupported("gain map scaling format"));
    }
    Ok(())
}

/// Decode the complete YUV texture so interpolation can cross tile boundaries.
pub(crate) fn decode(image: PrimaryImage<'_>, threads: u32) -> Result<PlanarImage, DecodeError> {
    use DecodeError::{Invalid, Limit, Unsupported};
    if !(1..=64).contains(&threads) {
        return Err(Invalid("thread count"));
    }
    let grid = match image {
        PrimaryImage::Coded(item) => {
            if item.width.max(item.height) > MAX_SOURCE_DIMENSION {
                return Err(Limit);
            }
            if item.has_auxiliary || item.has_transform {
                return Err(Unsupported("gain map layout"));
            }
            let color = signal(item.color);
            return with_coded(item, threads, None, |picture| {
                let view = picture.view();
                check_format(view.format(), color)?;
                let mut image = view.to_planar()?;
                image.source_color = color;
                Ok(image)
            })?;
        }
        PrimaryImage::Grid(grid) => grid,
    };
    if grid.width.max(grid.height) > MAX_SOURCE_DIMENSION {
        return Err(Limit);
    }
    if grid.has_auxiliary
        || grid.has_alpha
        || grid.clean_aperture.is_some()
        || !grid.orientation.is_empty()
        || grid_format(&grid)? != Format::I420
    {
        return Err(Unsupported("gain map grid layout"));
    }
    let color = signal(grid.color);
    check_format(Format::I420, color)?;
    if grid.tiles.iter().any(|tile| tile.has_transform) {
        // Assemble in display coordinates before scaling any plane. Odd
        // child crops can promote 420 to 444. Such a texture cannot go
        // through the 420 scaler without an extra quantization step.
        let mut image = crate::grid::planar::assemble(&grid, threads, None)?;
        check_format(image.format, color)?;
        image.source_color = color;
        return Ok(image);
    }
    // The grid parser validates tile count, uniform shape and full coverage.
    // Internal edges must be chroma-aligned; the canvas may end on odd samples.
    let first = grid.tiles.first().ok_or(Invalid("empty grid"))?;
    if (grid.columns > 1 && first.width & 1 != 0) || (grid.rows > 1 && first.height & 1 != 0) {
        return Err(Unsupported("unaligned gain map tiles"));
    }
    let len = PlanarInfo::required_bytes(grid.width, grid.height, Format::I420).ok_or(Limit)?;
    let mut bytes = reserve_pixels(len)?;
    bytes.resize(len, 0);
    let canvas = (grid.width as usize, grid.height as usize);
    let cols = grid.columns as usize;
    let mut tile_color = None;
    for (i, tile) in grid.tiles.iter().enumerate() {
        let origin = (
            i % cols * tile.width as usize,
            i / cols * tile.height as usize,
        );
        with_tile(tile, 1, None, |picture| {
            let view = picture.view();
            let value = view.source_color();
            if *tile_color.get_or_insert(value) != value {
                return Err(Unsupported("mixed gain map grid color signals"));
            }
            copy_tile(&view, &mut bytes, canvas, origin)
        })??;
    }
    Ok(PlanarImage {
        width: grid.width,
        height: grid.height,
        source_color: color,
        format: Format::I420,
        bytes,
    })
}

fn copy_tile(
    view: &PlaneView<'_>,
    dst: &mut [u8],
    (w, h): (usize, usize),
    (x, y): (usize, usize),
) -> Result<(), DecodeError> {
    let mut offset = 0;
    for plane in 0..3 {
        let d = if plane == 0 { 1 } else { 2 };
        let stride = w.div_ceil(d);
        let rows = h.div_ceil(d);
        let (tw, th) = view
            .dimensions(plane)
            .ok_or(DecodeError::Invalid("gain map plane"))?;
        let width = tw.min(stride - x / d);
        for r in 0..th.min(rows - y / d) {
            let start = offset + (y / d + r) * stride + x / d;
            let src = view
                .row(plane, r)
                .ok_or(DecodeError::Invalid("gain map row"))?;
            dst[start..start + width].copy_from_slice(&src[..width]);
        }
        offset += rows * stride;
    }
    Ok(())
}

pub(crate) fn scale(gain: &PlanarImage, width: u32, height: u32) -> Result<Vec<u8>, DecodeError> {
    check_format(gain.format, gain.source_color)?;
    let src = PlanarInfo::required_bytes(gain.width, gain.height, gain.format)
        .ok_or(DecodeError::Limit)?;
    if src != gain.bytes.len() {
        return Err(DecodeError::Invalid("gain map planes"));
    }
    // Three RGB bytes per pixel. Use the same picture limit as planar output.
    let size = PlanarInfo::required_bytes(width, height, Format::I444).ok_or(DecodeError::Limit)?;
    let (sw, sh) = (gain.width as usize, gain.height as usize);
    let (w, h) = (width as usize, height as usize);
    if gain.width.max(gain.height) > MAX_SOURCE_DIMENSION {
        return Err(DecodeError::Limit);
    }
    // Within this range the reference box filter reduces to at most bilinear.
    if sw > 2 * w || sh > 2 * h || w > 8 * sw || h > 8 * sh {
        return Err(DecodeError::Unsupported("gain map scale ratio"));
    }
    let (luma, uv) = gain.bytes.split_at(sw * sh);
    let (cb, cr) = uv.split_at(uv.len() / 2);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let cs = (sw.div_ceil(2), sh.div_ceil(2));
    let mut rgb = reserve_pixels(size)?;
    // One luma row and a rolling pair of rows for each chroma plane.
    let mut scratch = reserve_pixels(w + 4 * cw)?;
    scratch.resize(w + 4 * cw, 0);
    let (yr, uv) = scratch.split_at_mut(w);
    let (u, v) = uv.split_at_mut(2 * cw);
    let chroma: [f32; 256] = std::array::from_fn(|i| (i as f32 - 128.) / 255.);
    for y in 0..h {
        scale_row(luma, (sw, sh), h, y, yr);
        let next = y.div_ceil(2);
        if (y == 0 || y & 1 == 1) && next < ch {
            let offset = (next & 1) * cw;
            scale_row(cb, cs, ch, next, &mut u[offset..offset + cw]);
            scale_row(cr, cs, ch, next, &mut v[offset..offset + cw]);
        }
        let a = ((y / 2) & 1) * cw;
        let b = (neighbor(y, ch) & 1) * cw;
        for (x, &sample) in yr.iter().enumerate() {
            let i = x / 2;
            let j = neighbor(x, cw);
            let filter = |p: &[u8]| {
                let value = |k: usize| chroma[p[k] as usize];
                (9. / 16.) * value(a + i)
                    + (3. / 16.) * value(a + j)
                    + (3. / 16.) * value(b + i)
                    + (1. / 16.) * value(b + j)
            };
            rgb.extend_from_slice(&rgb8(sample, filter(u), filter(v)));
        }
    }
    Ok(rgb)
}

// Matrix 2 (unspecified) falls back to BT.601 in libavif. Keep the
// intermediate f32 precision through quantization to match its RGB8 codes.
fn rgb8(sample: u8, u: f32, v: f32) -> [u8; 3] {
    const KR: f32 = 0.299;
    const KB: f32 = 0.114;
    const KG: f32 = 1. - KR - KB;
    let y = sample as f32 / 255.;
    let quantize = |n: f32| (n * 255. + 0.5) as u8;
    [
        quantize(y + 2. * (1. - KR) * v),
        quantize(y - 2. * (KR * (1. - KR) * v + KB * (1. - KB) * u) / KG),
        quantize(y + 2. * (1. - KB) * u),
    ]
}

// The secondary sample for a centered 2:1 expansion, extending edge pixels.
fn neighbor(pos: usize, len: usize) -> usize {
    if pos & 1 == 0 {
        (pos / 2).saturating_sub(1)
    } else {
        (pos / 2 + 1).min(len - 1)
    }
}

// 16.16 coordinates. Reduction centers each footprint; expansion aligns
// endpoints with an epsilon so that both taps stay inside the input plane.
fn axis(src: usize, dst: usize) -> (usize, usize) {
    if dst <= src {
        let step = (src << 16) / dst;
        (step / 2 - 32768, step)
    } else {
        (0, ((src - 1) << 16).saturating_sub(1) / (dst - 1))
    }
}

fn mix(a: u8, b: u8, pos: usize, bits: u32) -> u8 {
    let scale = 1 << bits;
    let f = (pos as u32 & 65535) >> (16 - bits);
    ((a as u32 * (scale - f) + b as u32 * f + scale / 2) >> bits) as u8
}

fn scale_row(src: &[u8], (sw, sh): (usize, usize), h: usize, y: usize, out: &mut [u8]) {
    let w = out.len();
    let row = |r: usize| &src[r * sw..(r + 1) * sw];
    if (sw, sh) == (w, h) {
        out.copy_from_slice(row(y));
        return;
    }
    let (start, step) = axis(sh, h);
    let py = start + y * step;
    if sw == 1 {
        // The reference disables filtering on single-column planes.
        let r = if w == 1 {
            py
        } else {
            let dy = (sh << 16) / h;
            dy / 2 + y * dy
        };
        out.fill(src[r >> 16]);
        return;
    }
    if w.div_ceil(2) == sw && (h.div_ceil(2) == sh || sh == 1 || h == sh) {
        // The dedicated 2x path rounds once after combining all four taps.
        let (a, b) = if sh == 1 || h == sh {
            let r = row(y.min(sh - 1));
            (r, r)
        } else {
            (row(y / 2), row(neighbor(y, sh)))
        };
        for (x, p) in out.iter_mut().enumerate() {
            let i = x / 2;
            let j = if x + 1 == w { i } else { neighbor(x, sw) };
            *p = ((9 * a[i] as u16 + 3 * a[j] as u16 + 3 * b[i] as u16 + b[j] as u16 + 8) >> 4)
                as u8;
        }
        return;
    }
    // Generic separable filtering rounds after each pass. The reference
    // changes pass order on vertical enlargement, and tap precision on ARM.
    const X_BITS: u32 = if cfg!(any(target_arch = "arm", target_arch = "aarch64")) {
        16
    } else {
        7
    };
    let a = row(py >> 16);
    let b = row(((py >> 16) + 1).min(sh - 1));
    let (start, step) = axis(sw, w);
    for (x, p) in out.iter_mut().enumerate() {
        let px = start + x * step;
        let i = px >> 16;
        let j = (i + 1).min(sw - 1);
        *p = if h > sh {
            mix(
                mix(a[i], a[j], px, X_BITS),
                mix(b[i], b[j], px, X_BITS),
                py,
                8,
            )
        } else {
            mix(mix(a[i], b[i], py, 8), mix(a[j], b[j], py, 8), px, X_BITS)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart() -> PlanarImage {
        PlanarImage {
            width: 3,
            height: 3,
            format: Format::I420,
            source_color: Nclx {
                primaries: 2,
                transfer: 2,
                matrix: 2,
                full_range: true,
            },
            bytes: vec![
                10, 50, 90, 130, 170, 210, 250, 180, 20, // Y
                85, 143, 196, 80, // Cb
                222, 159, 61, 99, // Cr
            ],
        }
    }

    #[test]
    fn container_gain_colour_has_its_own_defaults() {
        let mut colour = signal(None);
        assert!(colour.full_range);
        assert_eq!(
            (colour.primaries, colour.transfer, colour.matrix),
            (2, 2, 2)
        );
        colour.full_range = false;
        assert_eq!(signal(Some(colour)), colour);
        assert!(check_format(Format::I420, signal(Some(colour))).is_err());
    }

    #[test]
    fn clips_tiles_to_odd_canvas_before_chroma_interpolation() {
        struct Tile;
        impl heif_pixels::Planes for Tile {
            fn row(&self, plane: usize, row: usize) -> &[u8] {
                match (plane, row) {
                    (0, 0) => &[1, 2],
                    (0, 1) => &[3, 4],
                    (1, 0) => &[5],
                    (2, 0) => &[6],
                    _ => unreachable!(),
                }
            }
        }
        let view = PlaneView::new(&Tile, 2, 2, chart().source_color, Format::I420);
        let mut dst = [0; 17];
        for origin in [(0, 0), (2, 0), (0, 2), (2, 2)] {
            copy_tile(&view, &mut dst, (3, 3), origin).unwrap();
        }
        assert_eq!(dst, [1, 2, 1, 3, 4, 3, 1, 2, 1, 5, 5, 5, 5, 6, 6, 6, 6]);
    }

    #[test]
    fn reference_rgb_for_odd_chroma_edges_and_reduction() {
        // Generated from this chart via avifImageScale + avifImageYUVToRGB.
        assert_eq!(
            scale(&chart(), 3, 5).unwrap(),
            [
                142, 0, 0, 160, 4, 0, 156, 56, 91, 174, 27, 18, 196, 73, 74, 201, 125, 147, 178,
                106, 127, 209, 151, 164, 231, 202, 198, 182, 185, 236, 166, 175, 199, 107, 125, 96,
                186, 255, 255, 124, 198, 234, 0, 46, 0
            ]
        );
        assert_eq!(
            scale(&chart(), 2, 2).unwrap(),
            [61, 45, 48, 121, 105, 108, 221, 205, 208, 107, 91, 94]
        );
    }

    #[test]
    fn doubled_planes_round_once_and_generic_scaling_keeps_axis_precision() {
        let mut out = [0; 6];
        scale_row(&[1, 0, 2, 5, 3, 6], (3, 2), 4, 1, &mut out);
        assert_eq!(out, [2, 2, 1, 1, 2, 3]);
        scale_row(&[0, 255], (2, 1), 1, 0, &mut out);
        if cfg!(any(target_arch = "arm", target_arch = "aarch64")) {
            assert_eq!(out, [0, 51, 102, 153, 204, 255]);
        } else {
            assert_eq!(out, [0, 50, 102, 151, 203, 253]);
        }
    }

    #[test]
    fn rejects_bad_layout_color_and_dimensions() {
        let mut gain = chart();
        assert!(scale(&gain, 0, 1).is_err());
        assert!(scale(&gain, u32::MAX, 2).is_err());
        assert!(scale(&gain, 1, 1).is_err());
        gain.source_color.full_range = false;
        assert!(scale(&gain, 3, 3).is_err());
        gain.source_color.full_range = true;
        gain.bytes.pop();
        assert!(scale(&gain, 3, 3).is_err());
    }
}
