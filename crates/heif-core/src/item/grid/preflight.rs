// SPDX-License-Identifier: LGPL-3.0-or-later
//! Opt-in checks for sending a flat AVIF grid to a strict still reader.
use super::{Error, Grid, ImageIndex, Result};
use crate::{
    FileType,
    pair::{avif_grid_aligned, config_layout},
};

impl<'a> ImageIndex<'a> {
    /// Check the primary AVIF grid's declared geometry and sample formats
    /// before export. Require an `avif` major or compatible brand, full-sized
    /// equal tiles of at least 64 × 64, chroma-aligned grid and tile dimensions
    /// and, when present, a matching monochrome alpha raster at the same depth.
    ///
    /// This inspects the container, not the compressed samples. It makes no
    /// claim about decoder availability or full AVIF conformance. The regular
    /// [Self::grid] and [Self::avif_alpha_grid] APIs retain independent depths.
    pub fn preflight_avif_grid(&self) -> Result<Grid<'a>> {
        let ty = FileType::parse(self.file).map_err(|_| Error::Invalid("ftyp"))?;
        if ty.major_brand != *b"avif" && !ty.compatible_brands().any(|brand| brand == *b"avif") {
            return Err(Error::Unsupported("AVIF still brand"));
        }
        let grid = self.grid()?;
        let (_, depth) = grid.delivery_layout(true)?;
        if let Some(alpha) = self.avif_alpha_grid()? {
            let tiled = self
                .item(alpha.id)
                .is_some_and(|item| &item.kind == b"grid");
            let (sampling, alpha_depth) = alpha.delivery_layout(tiled)?;
            if sampling != 0 || alpha_depth != depth {
                return Err(Error::Unsupported("AVIF grid alpha format"));
            }
            if (grid.width, grid.height) != (alpha.width, alpha.height)
                || grid.display_dimensions()? != alpha.display_dimensions()?
            {
                return Err(Error::Invalid("AVIF grid alpha dimensions"));
            }
        }
        Ok(grid)
    }
}

impl Grid<'_> {
    fn delivery_layout(&self, tiled: bool) -> Result<(u8, u8)> {
        let tile_size = self.tile_dimensions()?;
        if tiled && tile_size.0.min(tile_size.1) < 64 {
            return Err(Error::Invalid("AVIF grid tile size"));
        }
        let mut common = None;
        for tile in &self.tiles {
            if &tile.kind != b"av01" {
                return Err(Error::Unsupported("AVIF grid codec"));
            }
            if (tile.width, tile.height) != tile_size {
                return Err(Error::Invalid("AVIF grid stored dimensions"));
            }
            let config = tile.av1_config.ok_or(Error::Missing("av1C"))?;
            let [marker, level, flags, delay, ..] = *config else {
                return Err(Error::Invalid("av1C length"));
            };
            if delay & 0xe0 != 0 || (delay & 0x10 == 0 && delay & 15 != 0) {
                return Err(Error::Invalid("av1C reserved bits"));
            }
            // Initial delay, sample position and config OBUs do not affect
            // dimensions. Use the same profile/depth table as the grid muxer.
            let layout = config_layout(&[marker, level, flags & !3, 0], true)?;
            if common.replace(layout).is_some_and(|prev| prev != layout) {
                return Err(Error::Invalid("AVIF grid tile layout"));
            }
            if tile
                .pixel_depths
                .is_some_and(|d| d.iter().any(|&v| v != layout.1))
            {
                return Err(Error::Invalid("AVIF grid tile depth"));
            }
        }
        let (chroma, depth) = common.ok_or(Error::Missing("AVIF grid tile"))?;
        if self
            .pixel_depths
            .is_some_and(|d| d.iter().any(|&v| v != depth))
        {
            return Err(Error::Invalid("AVIF grid depth"));
        }
        if !avif_grid_aligned(chroma, tile_size)
            || !avif_grid_aligned(chroma, (self.width, self.height))
        {
            return Err(Error::Invalid("AVIF grid chroma alignment"));
        }
        Ok((chroma, depth))
    }
}
