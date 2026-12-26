// SPDX-License-Identifier: LGPL-3.0-or-later
//! A differently tiled alpha collapses a nested Grid into a single C tile.
//! Validate the entire graph first, then stream each child into the stored
//! canvas. The origin and aperture of the root apply only at the tile API.
use super::tiles::{Grid, visit_child};
use crate::{Error, Failure, context::Handle, options::Settings};
use heif_core::ImageIndex;
use heif_pixels::{PlanarImage, PlanarInfo, PlaneView, reserve_pixels};

pub(super) fn assemble(h: &Handle, data: &[u8], settings: &Settings) -> Result<PlanarImage, Error> {
    let index = ImageIndex::parse(data).map_err(Failure::from)?;
    // Preserve independent color/alpha role checks and aggregate graph limits
    // even though the C API requests the two untransformed canvases separately.
    let (color, alpha, _) = index.derived_primary_graphs().map_err(Failure::from)?;
    let root = if h.info.primary {
        color.root()
    } else {
        alpha.as_ref().ok_or(Failure::Invalid)?.root()
    };
    if root.item.id != h.info.id || settings.has_callbacks() {
        return Err(Failure::UnsupportedFeature.into());
    }
    let layout = Grid::read(h)?.layout;
    let mut output = None;
    for (i, &id) in root.inputs.iter().enumerate() {
        let child = h.related(id)?;
        let _charge = h.limits().reserve_decode(&child.info, 99, data)?;
        let x = (i as u32 % layout.num_columns)
            .checked_mul(layout.tile_width)
            .ok_or(Failure::Limit)?;
        let y = (i as u32 / layout.num_columns)
            .checked_mul(layout.tile_height)
            .ok_or(Failure::Limit)?;
        visit_child(&child, data, settings, |view, mask, _| {
            if mask.is_some()
                || (view.width(), view.height()) != (layout.tile_width, layout.tile_height)
            {
                return Err(Failure::Invalid);
            }
            if output.is_none() {
                let (width, height) = (layout.image_width, layout.image_height);
                let format = view.format();
                let len =
                    PlanarInfo::required_bytes(width, height, format).ok_or(Failure::Limit)?;
                let mut bytes = reserve_pixels(len)?;
                bytes.resize(len, 0);
                output = Some(PlanarImage {
                    width,
                    height,
                    format,
                    source_color: view.source_color(),
                    bytes,
                });
            }
            paste(
                output.as_mut().ok_or(Failure::Invalid)?,
                view,
                x as usize,
                y as usize,
            )
        })?;
    }
    Ok(output.ok_or(Failure::Invalid)?)
}

fn paste(dst: &mut PlanarImage, src: PlaneView<'_>, x: usize, y: usize) -> Result<(), Failure> {
    let fmt = dst.format;
    if src.format() != fmt || x >= dst.width as usize || y >= dst.height as usize {
        return Err(Failure::Invalid);
    }
    let unit = fmt.bytes_per_sample();
    let mut start = 0;
    for p in 0..fmt.plane_count() {
        let (dx, dy) = if p == 0 {
            (1, 1)
        } else {
            (fmt.chroma_divisor(), fmt.chroma_divisor_y())
        };
        // The HEIF grid requires internal cell boundaries to align to the
        // sampling lattice. Only the outer edges can clip a chroma sample.
        if x % dx != 0 || y % dy != 0 {
            return Err(Failure::Invalid);
        }
        let width = (dst.width as usize).div_ceil(dx);
        let height = (dst.height as usize).div_ceil(dy);
        let (w, h) = src.dimensions(p).ok_or(Failure::Invalid)?;
        let row_bytes = (width - x / dx).min(w) * unit;
        for row in 0..(height - y / dy).min(h) {
            let offset = start + ((y / dy + row) * width + x / dx) * unit;
            let bytes = src.row(p, row).ok_or(Failure::Invalid)?;
            dst.bytes[offset..offset + row_bytes].copy_from_slice(&bytes[..row_bytes]);
        }
        start += width * height * unit;
    }
    Ok(())
}
