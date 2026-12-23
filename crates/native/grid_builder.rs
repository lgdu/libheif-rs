// SPDX-License-Identifier: LGPL-3.0-or-later
//! Incremental packed-pixel input for a single Grid primary.
use crate::{
    EncodeError::{self, Invalid, Limit},
    GridEncodeOptions,
    encoder::grid::{EncodedTile, assemble, encode_one, layout, pad_tile},
};

/// Compress one RGB8 or RGBA8 tile at a time, in any order.
///
/// Tile coordinates are zero-based, with the origin at the top left. The
/// encoder retains the compressed tiles until [Self::finish], without
/// retaining the source pixels or requiring a full uncompressed canvas.
/// Each [Self::add_tile] uses the entire thread budget. `tile_workers`
/// controls parallel submission only in [crate::encode_grid] and
/// [crate::encode_grid_rgba].
pub struct GridEncoder {
    size: (u32, u32),
    columns: u32,
    rows: u32,
    options: GridEncodeOptions,
    premultiplied: Option<bool>,
    tiles: Vec<EncodedTile>,
    remaining: usize,
    bytes: usize,
}

impl GridEncoder {
    /// Start an RGB8 grid for the given visible canvas.
    pub fn new(width: u32, height: u32, options: GridEncodeOptions) -> Result<Self, EncodeError> {
        Self::create(width, height, None, options)
    }

    /// Start an RGBA8 grid. The flag describes the supplied colour
    /// samples and must be the same for every tile. No multiplication
    /// is performed. Coverage is lossless by default.
    pub fn new_rgba(
        width: u32,
        height: u32,
        premultiplied: bool,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        Self::create(width, height, Some(premultiplied), options)
    }

    fn create(
        width: u32,
        height: u32,
        premultiplied: Option<bool>,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        let (columns, rows) = layout(width, height, options, premultiplied.is_some())?;
        let count = (columns * rows) as usize;
        Ok(Self {
            size: (width, height),
            columns,
            rows,
            options,
            premultiplied,
            // No valid single-image file is empty. Empty colour marks a free slot.
            tiles: vec![EncodedTile::default(); count],
            remaining: count,
            bytes: 0,
        })
    }

    /// Number of columns, including a partial final column.
    pub fn columns(&self) -> u32 {
        self.columns
    }

    /// Number of rows, including a partial final row.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Number of tiles still required before the file can be written.
    pub fn remaining(&self) -> usize {
        self.remaining
    }

    /// Visible width and height of a tile, excluding right and bottom padding.
    pub fn tile_dimensions(&self, x: u32, y: u32) -> Result<(u32, u32), EncodeError> {
        if x >= self.columns || y >= self.rows {
            return Err(Invalid("grid tile coordinates"));
        }
        let (tw, th) = self.options.tile_size;
        Ok((
            (self.size.0 - x * tw).min(tw),
            (self.size.1 - y * th).min(th),
        ))
    }

    /// Supply tightly packed pixels for one previously empty slot.
    ///
    /// Edge tiles can use [Self::tile_dimensions] or the full encoded
    /// dimensions. In the former case the last visible row and column
    /// are repeated. An invalid or failed submission leaves all slots intact.
    pub fn add_tile(&mut self, x: u32, y: u32, pixels: &[u8]) -> Result<(), EncodeError> {
        let visible = self.tile_dimensions(x, y)?;
        let id = (y * self.columns + x) as usize;
        if !self.tiles[id].0.is_empty() {
            return Err(Invalid("duplicate grid tile"));
        }
        let alpha = self.premultiplied.is_some();
        let len = |(w, h): (u32, u32)| w as usize * h as usize * if alpha { 4 } else { 3 };
        let tile = self.options.tile_size;
        let mut scratch = Vec::new();
        let src = if pixels.len() == len(tile) {
            pixels
        } else if pixels.len() == len(visible) {
            pad_tile(&mut scratch, pixels, visible, (0, 0), tile, alpha)?;
            &scratch
        } else {
            return Err(Invalid("grid tile buffer length"));
        };
        let encoded = encode_one(src, self.options, alpha, self.size)?;
        // Bound retained single-image files, including headers. The muxer
        // separately checks the final container against the same byte limit.
        let bytes = self
            .bytes
            .checked_add(encoded.0.len())
            .and_then(|n| n.checked_add(encoded.1.as_ref().map_or(0, Vec::len)))
            .filter(|&n| n <= 256 << 20)
            .ok_or(Limit)?;
        self.tiles[id] = encoded;
        self.bytes = bytes;
        self.remaining -= 1;
        Ok(())
    }

    /// Write a complete grid in raster order. Missing tiles are an error.
    /// The encoder remains usable if called before the grid is complete.
    pub fn finish(&self) -> Result<Vec<u8>, EncodeError> {
        if self.remaining != 0 {
            return Err(Invalid("incomplete grid"));
        }
        assemble(&self.tiles, self.size, self.premultiplied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EncodeMode, decode, decode_rgba, encode_grid, encode_grid_rgba};

    fn options() -> GridEncodeOptions {
        GridEncodeOptions {
            tile_size: (64, 64),
            color: EncodeMode::Lossless,
            ..Default::default()
        }
    }

    // Port the seven RGB probes from libheif v1.23.7 tests/encode_grid.cc.
    // The original pads the outer tiles with zeroes to 128 by 128. This
    // exercises caller-supplied padding in addition to visible-only input.
    #[test]
    fn upstream_gradient_roundtrip_checks_right_bottom_and_corner_tiles() {
        const WIDTH: u32 = 451;
        const HEIGHT: u32 = 461;
        const TILE: u32 = 128;
        let gradient = |x: u32, y: u32| {
            [
                (30 + x * 200 / WIDTH) as u8,
                (30 + y * 200 / HEIGHT) as u8,
                128,
            ]
        };
        let opts = GridEncodeOptions {
            tile_size: (TILE, TILE),
            color: EncodeMode::Lossy(90),
            ..Default::default()
        };
        let mut writer = GridEncoder::new(WIDTH, HEIGHT, opts).unwrap();
        assert_eq!((writer.columns(), writer.rows()), (4, 4));
        for y in 0..4 {
            for x in 0..4 {
                let (w, h) = writer.tile_dimensions(x, y).unwrap();
                let mut tile = vec![0; (TILE * TILE * 3) as usize];
                for j in 0..h {
                    for i in 0..w {
                        let at = ((j * TILE + i) * 3) as usize;
                        tile[at..at + 3].copy_from_slice(&gradient(x * TILE + i, y * TILE + j));
                    }
                }
                writer.add_tile(x, y, &tile).unwrap();
            }
        }
        let image = decode(&writer.finish().unwrap()).unwrap();
        assert_eq!((image.width, image.height), (WIDTH, HEIGHT));
        for (x, y) in [
            (10, 10),
            (200, 200),
            (448, 100),
            (448, 200),
            (100, 458),
            (200, 458),
            (448, 458),
        ] {
            let at = ((y * WIDTH + x) * 3) as usize;
            for (actual, expected) in image.rgb[at..at + 3].iter().zip(gradient(x, y)) {
                assert!(
                    actual.abs_diff(expected) <= 15,
                    "at {x},{y}: {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn incomplete_duplicate_and_bad_submissions_are_recoverable() {
        let mut grid = GridEncoder::new(67, 65, options()).unwrap();
        assert_eq!((grid.columns(), grid.rows(), grid.remaining()), (2, 2, 4));
        assert_eq!(grid.tile_dimensions(1, 1).unwrap(), (3, 1));
        assert!(grid.tile_dimensions(u32::MAX, 1).is_err());
        assert!(grid.add_tile(0, 2, &[]).is_err());
        assert!(grid.add_tile(1, 1, &[0; 8]).is_err());
        assert_eq!(grid.remaining(), 4);
        grid.add_tile(1, 1, &[9; 9]).unwrap();
        assert!(grid.add_tile(1, 1, &[8; 9]).is_err());
        assert_eq!(grid.remaining(), 3);
        assert!(grid.finish().is_err());
        grid.add_tile(0, 1, &[4; 64 * 3]).unwrap();
        grid.add_tile(1, 0, &[2; 64 * 3 * 3]).unwrap();
        grid.add_tile(0, 0, &[1; 64 * 64 * 3]).unwrap();
        assert_eq!(grid.remaining(), 0);
        let file = grid.finish().unwrap();
        let rgb = decode(&file).unwrap().rgb;
        for (i, p) in rgb.chunks_exact(3).enumerate() {
            let slot = usize::from(i % 67 >= 64) + 2 * usize::from(i / 67 >= 64);
            assert_eq!(p, &[[1; 3], [2; 3], [4; 3], [9; 3]][slot]);
        }
        assert!(encode_grid(&rgb, 67, 65, options()).unwrap() == file);
    }

    #[test]
    fn rgba_grid_accepts_padded_input_and_preserves_the_prem_flag() {
        let mut writer = GridEncoder::new_rgba(73, 35, true, options()).unwrap();
        let row = [7, 11, 13, 20];
        writer.add_tile(1, 0, &row.repeat(64 * 64)).unwrap();
        writer.add_tile(0, 0, &row.repeat(64 * 35)).unwrap();
        let file = writer.finish().unwrap();
        let decoded = decode_rgba(&file).unwrap();
        assert!(decoded.premultiplied);
        assert!(decoded.rgba == row.repeat(73 * 35));
        assert!(encode_grid_rgba(&decoded.rgba, 73, 35, true, options()).unwrap() == file);
    }
}
