// SPDX-License-Identifier: LGPL-3.0-or-later
//! AVIF allows a single set of coded inputs to provide both colour and Y coverage.
use crate::{DecodeError, grid_format};
use heif_core::Grid;

pub(super) fn shared_tiles(color: &Grid<'_>, alpha: &mut Grid<'_>) -> Result<bool, DecodeError> {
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
        return Err(DecodeError::Invalid("shared alpha pixel depth"));
    }
    Ok(shared)
}
