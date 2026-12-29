// SPDX-License-Identifier: LGPL-3.0-or-later
//! A vendor profile can identify an I420 grid as a scalar gain map.
//! Preserve native Y codes even when an odd crop would upsample chroma.
use super::{
    DecodeError::Container, Format, Grid, Invalid, Luma, Orientation, Output, Result, Target,
    Transform, Unsupported, check_neutral_region, native::Timing, planar, with_tile,
};

type Size = (u32, u32);
type Rect = (u32, u32, u32, u32);

fn axes(t: Transform, (w, h): Size) -> Size {
    if t.transpose { (h, w) } else { (w, h) }
}

// Reverse a rotation/reflection on a half-open rectangle. The input size
// is the size *before* the transform. Undo flips in display coordinates.
fn undo(t: Transform, size: Size, (x, y, w, h): Rect) -> Result<Rect> {
    let (width, height) = axes(t, size);
    if x > width || y > height || w > width - x || h > height - y {
        return Err(Invalid("gain map visible rectangle"));
    }
    let x = if t.flip_x { width - x - w } else { x };
    let y = if t.flip_y { height - y - h } else { y };
    let (x, y) = axes(t, (x, y));
    let (w, h) = axes(t, (w, h));
    Ok((x, y, w, h))
}

fn source(
    size: Size,
    ops: &[Orientation],
    clap: Option<&[u8]>,
    index: usize,
    visible: Option<Rect>,
) -> Result<Rect> {
    let (before, after) = ops
        .split_at_checked(index)
        .ok_or(Invalid("gain crop order"))?;
    let before = Transform::new(before);
    let (w, h) = axes(before, size);
    let (left, top, w, h) = match clap {
        Some(c) => heif_core::grid_crop(w, h, c).map_err(Container)?,
        None => (0, 0, w, h),
    };
    // A transform following the last crop cannot change which pixels
    // are visible unless the enclosing canvas clips this child.
    let (x, y, w, h) = match visible {
        Some(r) => undo(Transform::new(after), (w, h), r)?,
        None => (0, 0, w, h),
    };
    undo(before, size, (left + x, top + y, w, h))
}

fn intersect((x, y, w, h): Rect, (left, top): Size, (tw, th): Size) -> Option<Rect> {
    let start = x.saturating_sub(left);
    let end = (x + w).saturating_sub(left).min(tw);
    let first = y.saturating_sub(top);
    let last = (y + h).saturating_sub(top).min(th);
    (end > start && last > first).then(|| (start, first, end - start, last - first))
}

pub(super) fn render(
    grid: &Grid<'_>,
    threads: u32,
    timing: Option<&mut Timing>,
    profile: Luma,
) -> Result<Output> {
    let tolerance = match profile {
        Luma::Samsung => None,
        Luma::Vivid(layout) => Some(u8::from(layout == heif_core::VividLayout::MatchingCurve)),
        Luma::Mono => return Err(Unsupported("expected monochrome gain map")),
    };
    let size = grid.tile_dimensions().map_err(Container)?;
    let visible = source(
        (grid.width, grid.height),
        &grid.orientation,
        grid.clean_aperture,
        grid.crop_index,
        None,
    )?;
    let image = planar::assemble_using(grid, threads, timing, |i, timer| {
        let item = &grid.tiles[i];
        let ops = grid.tile_orientation(i);
        let index = grid.tile_crop_index(i);
        let mut coded = item.coded_view();
        if item.has_transform {
            coded.color = None;
        }
        let image = with_tile(&coded, 1, timer, |pic| {
            let view = pic.view();
            if view.format() != Format::I420 {
                return Err(Unsupported("expected 8-bit 4:2:0 gain map"));
            }
            if let Some(tol) = tolerance {
                let origin = (
                    i as u32 % grid.columns * size.0,
                    i as u32 / grid.columns * size.1,
                );
                if let Some(region) = intersect(visible, origin, size) {
                    let (x, y, w, h) = source(
                        (item.width, item.height),
                        ops,
                        item.clean_aperture,
                        index,
                        Some(region),
                    )?;
                    check_neutral_region(
                        &view,
                        (x as usize, y as usize, w as usize, h as usize),
                        tol,
                    )?;
                }
            }
            Ok(view.luma().to_planar()?)
        })??;
        planar::transform(image, ops, item.clean_aperture, index, item.color)
    })?;
    planar::render(image, Target::Gain(profile))
}
