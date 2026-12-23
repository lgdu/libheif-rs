// SPDX-License-Identifier: LGPL-3.0-or-later
//! Join a colour canvas with its independently tiled coverage plane.
use crate::{
    DecodeError::{self, Container, Invalid, Unsupported},
    RgbaImage, WideFormat, WideImage,
    grid::{self, Target, Transform},
    grid_format,
    native::Timing,
};
use heif_core::{Grid, ImageIndex};
use heif_pixels::Output;

type Result<T> = std::result::Result<T, DecodeError>;

/// Decode the stored coverage independently. Only clear the opaque renderer
/// guard after validating the alpha plane and its displayed dimensions.
pub(super) fn coverage(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Option<Output>> {
    coverage_impl::<false>(index, color, threads, timing)
}

/// libavif takes the alpha range from the coded plane. Colour properties
/// associated with the alpha auxiliary cannot override this signal.
pub(super) fn coded_coverage(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
) -> Result<Option<Output>> {
    coverage_impl::<true>(index, color, threads, None)
}

fn coverage_impl<const CODED_RANGE: bool>(
    index: &ImageIndex<'_>,
    color: &mut Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
) -> Result<Option<Output>> {
    if !color.has_alpha {
        return Ok(None);
    }
    let mut alpha = index
        .avif_alpha_grid()
        .map_err(Container)?
        .ok_or(Invalid("missing alpha grid"))?;
    let size = |grid: &Grid<'_>| {
        Transform::new(&grid.orientation).axes(grid.width as usize, grid.height as usize)
    };
    if alpha.id == color.id
        && (alpha.tiles[0].width, alpha.tiles[0].height)
            != (color.tiles[0].width, color.tiles[0].height)
    {
        return Err(Invalid("per-tile alpha dimensions"));
    }
    // Two grids can derive their colour and coverage from exactly the
    // same coded tiles. In that case pixi describes one output plane
    // even though the shared sources carry chroma as well.
    let depth = grid_format(color)?.bit_depth();
    let shared = alpha.id != color.id
        && (alpha.rows, alpha.columns) == (color.rows, color.columns)
        && alpha
            .tiles
            .iter()
            .map(|t| t.id)
            .eq(color.tiles.iter().map(|t| t.id));
    if shared && alpha.pixel_depths.is_some_and(|p| p == [depth]) {
        alpha.pixel_depths = None;
    } else if shared && alpha.pixel_depths.is_some() {
        return Err(Invalid("shared alpha pixel depth"));
    }
    let fmt = grid_format(&alpha)?;
    if size(&alpha) != size(color) || (!shared && fmt.plane_count() != 1) {
        return Err(Unsupported("alpha dimensions or sampling"));
    }
    if CODED_RANGE {
        alpha.color = None;
        for tile in &mut alpha.tiles {
            tile.color = None;
        }
    }
    let out = grid::render(alpha, threads, timing, Target::Alpha)?;
    color.has_alpha = false;
    Ok(Some(out))
}

fn tiled_primary(index: &ImageIndex<'_>, id: Option<u32>) -> Result<bool> {
    let primary = index.primary_id();
    let tiled = |i| index.item(i).is_some_and(|v| &v.kind == b"grid");
    Ok(id.is_none_or(|v| v == primary)
        && (tiled(primary)
            || (index.auxiliary_images(primary).any(tiled)
                && index
                    .alpha_image_id(primary)
                    .map_err(Container)?
                    .is_some_and(tiled))))
}

pub(super) fn premultiplied(index: &ImageIndex<'_>) -> bool {
    // All callers resolved the primary first. For per-tile masks, grid_plane
    // validates every reverse link and requires a uniform association, so
    // checking the first colour tile suffices, even for reused tile IDs.
    let primary = index.primary_id();
    let first = index
        .references()
        .find(|r| r.from == primary && &r.kind == b"dimg")
        .map(|r| r.to);
    index
        .references()
        .any(|r| &r.kind == b"prem" && (r.from == primary || Some(r.from) == first))
}

pub(super) fn rgba8(
    index: &ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    mut timing: Option<&mut Timing>,
) -> Result<Option<RgbaImage>> {
    if !tiled_primary(index, id)? {
        return Ok(None);
    }
    let mut grid = index.iso_primary_grid().map_err(Container)?;
    if grid_format(&grid)?.bit_depth() != 8 {
        return Err(Unsupported("RGBA8 source depth"));
    }
    let mask = coverage(index, &mut grid, threads, timing.as_deref_mut())?;
    let rgb = grid::render(grid, threads, timing, Target::Rgb)?;
    let mut rgba = heif_pixels::reserve_pixels(rgb.bytes.len() / 3 * 4)?;
    for (i, p) in rgb.bytes.chunks_exact(3).enumerate() {
        rgba.extend_from_slice(p);
        rgba.push(match &mask {
            None => 255,
            Some(a) if a.format.bit_depth() == 8 => a.bytes[i],
            Some(a) => {
                let value = u16::from_le_bytes([a.bytes[i * 2], a.bytes[i * 2 + 1]]);
                a.format.rescale_alpha(value, rgb.format) as u8
            }
        });
    }
    Ok(Some(RgbaImage {
        width: rgb.width,
        height: rgb.height,
        source_color: rgb.color,
        premultiplied: premultiplied(index),
        rgba,
    }))
}

pub(super) fn wide(
    index: &ImageIndex<'_>,
    id: Option<u32>,
    threads: u32,
    format: WideFormat,
) -> Result<Option<(WideImage, bool)>> {
    if !tiled_primary(index, id)? {
        return Ok(None);
    }
    let mut grid = index.iso_primary_grid().map_err(Container)?;
    let mask = coverage(index, &mut grid, threads, None)?;
    let mut out = grid::render(grid, threads, None, Target::Wide(format))?;
    if let Some(mask) = mask {
        let step = mask.format.bytes_per_sample();
        for (pixel, a) in out
            .bytes
            .chunks_exact_mut(8)
            .zip(mask.bytes.chunks_exact(step))
        {
            let sample = if step == 1 {
                u16::from(a[0])
            } else {
                u16::from_le_bytes([a[0], a[1]])
            };
            let value = mask.format.wide_alpha(sample, out.format);
            let word = if format == WideFormat::RgbaLe {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            };
            pixel[6..].copy_from_slice(&word);
        }
    }
    Ok(Some((
        WideImage {
            width: out.width,
            height: out.height,
            bit_depth: out.format.bit_depth().max(10),
            bytes: out.bytes,
            source_color: out.color,
            format,
        },
        premultiplied(index),
    )))
}
