// SPDX-License-Identifier: LGPL-3.0-or-later
//! Bilinear sampling for one visible tile. Work in stored grid coordinates
//! until all required neighbours have contributed their outermost samples.
use super::super::chroma;
use super::*;
use crate::{Format, PlanarImage, PlanarInfo};
use heif_core::Orientation;
use heif_pixels::{ChromaFilter, reserve_pixels};

impl GridDecoder<'_> {
    /// Decode the visible rectangle of an opaque tile with the same bilinear
    /// chroma as a full canvas. Returns 4:4:4 at the original depth, or
    /// monochrome. Only subsampled axes need adjacent tiles (at most eight
    /// neighbours). For independent tile decoding use [Self::decode_visible_tile_planar].
    pub fn decode_visible_tile_interpolated(&self, x: u32, y: u32) -> Result<PlanarImage> {
        if self.has_alpha() {
            return Err(Unsupported("auxiliary alpha image"));
        }
        self.color.interpolated(self.request(x, y, true)?)
    }

    /// As [Self::decode_visible_tile_interpolated], preserving native alpha
    /// depth and association. An independently tiled mask still exposes the
    /// single whole-image request documented by [Self::tiling].
    pub fn decode_visible_tile_interpolated_with_alpha(
        &self,
        x: u32,
        y: u32,
    ) -> Result<crate::AlphaImage> {
        let at = self.request(x, y, true)?;
        let mask = self.mask(at)?.ok_or(Unsupported("missing alpha image"))?;
        alpha_grid::pack_planar(self.color.interpolated(at)?, mask, self.premultiplied)
    }
}

fn expand(image: PlanarImage) -> Result<PlanarImage> {
    if !matches!(image.format.chroma_id(), 1 | 2) {
        return Ok(image);
    }
    let target = match image.format.bit_depth() {
        8 => Format::I444,
        10 => Format::I444p10,
        _ => Format::I444p12,
    };
    Ok(image.resample_chroma(target, ChromaFilter::Bilinear)?)
}

// Preserve the true canvas extent as well as the decoded window. A flip
// of an odd-sized canvas can require promotion even on an even-sized tile.
struct Window {
    image: PlanarImage,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Window {
    fn orient(mut self, ops: &[Orientation]) -> Result<Self> {
        if ops.is_empty() {
            return Ok(self);
        }
        if chroma::needs_full_chroma(self.width, self.height, self.image.format, ops) {
            self.image = expand(self.image)?;
        }
        self.image = chroma::orient(self.image, ops)?;
        let t = Transform::new(ops);
        if t.transpose {
            std::mem::swap(&mut self.left, &mut self.top);
            std::mem::swap(&mut self.width, &mut self.height);
        }
        if t.flip_x {
            self.left = self.width - self.left - self.image.width;
        }
        if t.flip_y {
            self.top = self.height - self.top - self.image.height;
        }
        Ok(self)
    }

    fn aperture(mut self, clap: &[u8]) -> Result<Self> {
        let (x, y, w, h) =
            heif_core::grid_crop(self.width, self.height, clap).map_err(Container)?;
        if x as usize % self.image.format.chroma_divisor() != 0
            || y as usize % self.image.format.chroma_divisor_y() != 0
        {
            self.image = expand(self.image)?;
        }
        let l = x.saturating_sub(self.left);
        let t = y.saturating_sub(self.top);
        let r = (self.left + self.image.width).saturating_sub(x + w);
        let b = (self.top + self.image.height).saturating_sub(y + h);
        if (l, t, r, b) != (0, 0, 0, 0) {
            self.image = self.image.crop(l, r, t, b)?;
        }
        self.left = self.left.saturating_sub(x);
        self.top = self.top.saturating_sub(y);
        self.width = w;
        self.height = h;
        Ok(self)
    }

    fn finish(self, grid: &Grid<'_>, rect: (u32, u32, u32, u32)) -> Result<PlanarImage> {
        let initial = self.image.format;
        let window = if let Some(clap) = grid.clean_aperture {
            let (before, after) = grid
                .orientation
                .split_at_checked(grid.crop_index)
                .ok_or(Invalid("grid transformation order"))?;
            self.orient(before)?.aperture(clap)?.orient(after)?
        } else {
            self.orient(&grid.orientation)?
        };
        let mut image = window.image;
        // Match planar::transform for promotion caused by geometry. A
        // caller-requested final 4:4:4 expansion preserves the signal.
        if initial.chroma_id() != 3
            && image.format.chroma_id() == 3
            && !image.source_color.full_range
        {
            image = chroma::full_range(image)?;
        }
        image.source_color = heif_pixels::source_color(grid.color, image.source_color);
        image = expand(image)?;
        let (x, y, w, h) = rect;
        let dx = x
            .checked_sub(window.left)
            .ok_or(Invalid("grid window origin"))?;
        let dy = y
            .checked_sub(window.top)
            .ok_or(Invalid("grid window origin"))?;
        if dx + w > image.width || dy + h > image.height {
            return Err(Invalid("grid window extent"));
        }
        if (w, h) == (image.width, image.height) {
            return Ok(image);
        }
        Ok(image.extract_area(dx, dy, w, h)?)
    }
}

impl Plane<'_> {
    fn interpolated(&self, at: Request) -> Result<PlanarImage> {
        if at.whole {
            return expand(self.planar(at)?);
        }
        let i = self.index(at.x, at.y)?;
        check_depths(&self.grid, tile_format(&self.grid.tiles[i])?)?;
        self.neighbors(at, i, |i| planar::child(&self.grid, i, None))
    }

    pub(super) fn neighbors(
        &self,
        at: Request,
        i: usize,
        mut decode: impl FnMut(usize) -> Result<PlanarImage>,
    ) -> Result<PlanarImage> {
        let grid = &self.grid;
        let rect = self
            .tiling
            .visible_rect(at.x, at.y)
            .ok_or(Invalid("tile outside aperture"))?;
        let (tw, th) = grid.tile_dimensions().map_err(Container)?;
        let first = decode(i)?;
        let format = first.format;
        let dx = format.chroma_divisor() as u32;
        let dy = format.chroma_divisor_y() as u32;
        if grid.columns > 1 && tw % dx != 0 || grid.rows > 1 && th % dy != 0 {
            return Err(Unsupported("unaligned grid tiles"));
        }
        // One additional chroma sample on each side covers both phases
        // of the 3:1 bilinear kernel. 4:2:2 never fetches another row.
        let axis = |pos: u32, tile: u32, extent: u32, step: u32| -> Result<(u32, u32)> {
            let halo = if step > 1 { step } else { 0 };
            let start = pos
                .checked_mul(tile)
                .filter(|v| *v < extent)
                .ok_or(Invalid("grid tile origin"))?;
            let end = start.saturating_add(tile).saturating_add(halo).min(extent);
            Ok((start.saturating_sub(halo), end))
        };
        let (left, right) = axis(i as u32 % grid.columns, tw, grid.width, dx)?;
        let (top, bottom) = axis(i as u32 / grid.columns, th, grid.height, dy)?;
        let (width, height) = (right - left, bottom - top);
        let len = PlanarInfo::required_bytes(width, height, format).ok_or(Limit)?;
        let mut bytes = reserve_pixels(len)?;
        bytes.resize(len, 0);
        let mut image = PlanarImage {
            width,
            height,
            format,
            source_color: first.source_color,
            bytes,
        };
        let mut put = |idx: usize, tile: PlanarImage| -> Result<()> {
            if (tile.width, tile.height) != (tw, th) {
                return Err(Invalid("transformed tile dimensions"));
            }
            let x = idx as u32 % grid.columns * tw;
            let y = idx as u32 / grid.columns * th;
            planar::paste_region(
                &mut image,
                &tile,
                (
                    x.saturating_sub(left) as usize,
                    y.saturating_sub(top) as usize,
                ),
                (
                    left.saturating_sub(x) as usize,
                    top.saturating_sub(y) as usize,
                ),
            )
        };
        put(i, first)?;
        for row in top / th..bottom.div_ceil(th) {
            for col in left / tw..right.div_ceil(tw) {
                let j = (row * grid.columns + col) as usize;
                if i != j {
                    put(j, decode(j)?)?;
                }
            }
        }
        Window {
            image,
            left,
            top,
            width: grid.width,
            height: grid.height,
        }
        .finish(grid, rect)
    }
}
