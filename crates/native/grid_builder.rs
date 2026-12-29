// SPDX-License-Identifier: LGPL-3.0-or-later
//! Incremental pixel input for a single Grid primary.
use crate::{
    AlphaImage,
    EncodeError::{self, Invalid, Limit},
    Format, GridEncodeOptions, PlanarImage,
    encoder::grid::{EncodedTile, assemble_with_transforms, encode_one, layout, pad_tile, planar},
};
use heif_core::{GridTransform, Nclx};

#[path = "grid_builder/layer.rs"]
mod layer;
pub use layer::GridLayer;

#[derive(Clone, Copy)]
enum GridInput {
    Rgb,
    Rgb10,
    Rgba(bool),
    Coverage(Format),
    Planar {
        format: Format,
        color: Option<Nclx>,
        alpha: Option<(u8, bool)>,
    },
}

impl GridInput {
    fn association(self) -> Option<bool> {
        match self {
            Self::Rgba(premultiplied)
            | Self::Planar {
                alpha: Some((_, premultiplied)),
                ..
            } => Some(premultiplied),
            _ => None,
        }
    }
}

/// Compress one RGB8, RGBA8 or planar tile at a time, in any order.
///
/// Tile coordinates are zero-based, with the origin at the top left. The
/// encoder retains the compressed tiles until [Self::finish], without
/// retaining the source pixels or requiring a full uncompressed canvas.
/// Each tile submission uses the entire thread budget.
/// `tile_workers` controls parallel submission only in the
/// whole-image functions such as [crate::encode_grid_planar].
pub struct GridEncoder {
    size: (u32, u32),
    columns: u32,
    rows: u32,
    options: GridEncodeOptions,
    input: GridInput,
    tiles: Vec<EncodedTile>,
    remaining: usize,
    bytes: usize,
}

impl GridEncoder {
    /// Start an RGB8 grid for the given visible canvas.
    pub fn new(width: u32, height: u32, options: GridEncodeOptions) -> Result<Self, EncodeError> {
        Self::create(width, height, GridInput::Rgb, options)
    }

    /// Start a lossless full-range RGB10 grid, for instance the three
    /// channels of an ISO gain texture. Supply packed little-endian words
    /// (six bytes per pixel) through [Self::add_tile]. Use lossless colour.
    pub fn new_rgb10(
        width: u32,
        height: u32,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        if options.color != crate::EncodeMode::Lossless {
            return Err(Invalid("RGB10 requires lossless coding"));
        }
        Self::create(width, height, GridInput::Rgb10, options)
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
        Self::create(width, height, GridInput::Rgba(premultiplied), options)
    }

    /// Encode an independent alpha grid for [GridLayer::finish_with_alpha]
    /// or [GridLayer::finish_iso]. Use [Self::add_tile] with one full-range
    /// byte (8 bits) or one little-endian word (10 or 12 bits) per pixel.
    /// `options.alpha` selects compression. Set `options.color` to the base
    /// mode for the same AV1 signalling as a paired colour and alpha writer.
    pub fn new_alpha(
        width: u32,
        height: u32,
        bit_depth: u8,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        let format = crate::encode_rgba::alpha_format(&[], 0, bit_depth)?;
        if matches!(options.alpha, crate::EncodeMode::Lossy(101..)) {
            return Err(Invalid("grid encoder options"));
        }
        Self::create(width, height, GridInput::Coverage(format), options)
    }

    /// Start a monochrome or YUV grid with the sampling and bit depth
    /// of `format`. The first successful [Self::add_planar_tile] sets the
    /// colour profile. See [crate::encode_grid_planar] for restrictions.
    pub fn new_planar(
        width: u32,
        height: u32,
        format: Format,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        let input = GridInput::Planar {
            format,
            color: None,
            alpha: None,
        };
        Self::create(width, height, input, options)
    }

    /// Start a planar grid with independent 8-, 10- or 12-bit coverage.
    /// Supply one [AlphaImage] per slot with [Self::add_planar_tile_with_alpha].
    /// The premultiplication flag describes the input and does not modify it.
    /// Both grids use the same tile geometry, with up to 499 tiles each.
    /// See [crate::encode_grid_planar_with_alpha] for sample packing.
    pub fn new_planar_with_alpha(
        width: u32,
        height: u32,
        format: Format,
        alpha_bits: u8,
        premultiplied: bool,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        if !matches!(alpha_bits, 8 | 10 | 12) {
            return Err(Invalid("alpha depth"));
        }
        let input = GridInput::Planar {
            format,
            color: None,
            alpha: Some((alpha_bits, premultiplied)),
        };
        Self::create(width, height, input, options)
    }

    fn create(
        width: u32,
        height: u32,
        input: GridInput,
        options: GridEncodeOptions,
    ) -> Result<Self, EncodeError> {
        if let GridInput::Planar { format, .. } = input {
            planar::check_canvas((width, height), format)?;
        }
        let (columns, rows) = layout(width, height, options, input.association().is_some())?;
        let count = (columns * rows) as usize;
        Ok(Self {
            size: (width, height),
            columns,
            rows,
            options,
            input,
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

    fn slot(&self, x: u32, y: u32) -> Result<(usize, (u32, u32)), EncodeError> {
        let visible = self.tile_dimensions(x, y)?;
        let id = (y * self.columns + x) as usize;
        if !self.tiles[id].0.is_empty() {
            return Err(Invalid("duplicate grid tile"));
        }
        Ok((id, visible))
    }

    /// Supply one tile of a [Self::new_planar] grid. Pass either the
    /// complete tile or its [Self::tile_dimensions] visible extent.
    /// Every tile must use the same format and colour profile. A failed
    /// submission may be retried without changing any other slot.
    pub fn add_planar_tile(
        &mut self,
        x: u32,
        y: u32,
        image: &PlanarImage,
    ) -> Result<(), EncodeError> {
        self.add_planar(x, y, image, None)
    }

    /// Supply the colour and coverage of a [Self::new_planar_with_alpha]
    /// slot together, either as a full tile or its visible extent.
    /// The first successful submission sets the colour profile. Depth,
    /// format and premultiplication must match the constructor. A failed
    /// submission leaves both planes and the profile unchanged.
    pub fn add_planar_tile_with_alpha(
        &mut self,
        x: u32,
        y: u32,
        image: &AlphaImage,
    ) -> Result<(), EncodeError> {
        self.add_planar(
            x,
            y,
            &image.color,
            Some((&image.alpha, image.alpha_bit_depth, image.premultiplied)),
        )
    }

    fn add_planar(
        &mut self,
        x: u32,
        y: u32,
        image: &PlanarImage,
        coverage: Option<(&[u8], u8, bool)>,
    ) -> Result<(), EncodeError> {
        let GridInput::Planar {
            format,
            color,
            alpha,
        } = self.input
        else {
            return Err(Invalid("expected packed grid tile"));
        };
        let (id, visible) = self.slot(x, y)?;
        let size = (image.width, image.height);
        if (size != self.options.tile_size && size != visible)
            || image.format != format
            || color.is_some_and(|c| c != image.source_color)
            || coverage.map(|(_, bits, prem)| (bits, prem)) != alpha
        {
            return Err(Invalid("inconsistent planar grid tile"));
        }
        let mask = planar::check_pixels(image, coverage)?;
        let encoded = planar::encode_tile(image, mask, (0, 0), &mut Vec::new(), self.options)?;
        self.store(id, encoded)?;
        self.input = GridInput::Planar {
            format,
            color: Some(image.source_color),
            alpha,
        };
        Ok(())
    }

    /// Supply tightly packed pixels for one previously empty slot.
    ///
    /// Edge tiles can use [Self::tile_dimensions] or the full encoded
    /// dimensions. In the former case the last visible row and column
    /// are repeated. An invalid or failed submission leaves all slots intact.
    pub fn add_tile(&mut self, x: u32, y: u32, pixels: &[u8]) -> Result<(), EncodeError> {
        if matches!(self.input, GridInput::Planar { .. }) {
            return Err(Invalid("expected planar grid tile"));
        }
        let (id, visible) = self.slot(x, y)?;
        if let GridInput::Rgb10 = self.input {
            let packet = crate::encoder::grid::encode_rgb10_tile(pixels, visible, self.options)?;
            return self.store(id, (packet, None));
        }
        if let GridInput::Coverage(format) = self.input {
            let (w, h) = self.options.tile_size;
            let size = if pixels.len() == (w * h) as usize * format.bytes_per_sample() {
                (w, h)
            } else {
                visible
            };
            let mask = planar::mask(pixels, size, format.bit_depth(), false)?;
            let packet = planar::encode_mask(mask, size, (0, 0), &mut Vec::new(), self.options)?;
            return self.store(id, (packet, None));
        }
        let alpha = self.input.association().is_some();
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
        self.store(id, encoded)
    }

    fn store(&mut self, id: usize, encoded: EncodedTile) -> Result<(), EncodeError> {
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
        self.finish_with_transforms(&[], &[])
    }

    /// Write an experimental two-dimensional `tili` directory instead of
    /// a Grid. The same encoded tiles can be reused for both outputs.
    /// Alpha gets a second, independently coded monochrome directory.
    /// Every tile of each directory must have an identical codec template
    /// and no codec-level aperture. Pixel padding is clipped by the canvas.
    pub fn finish_tiled(&self, fields: heif_core::TiledFields) -> Result<Vec<u8>, EncodeError> {
        if self.remaining != 0 {
            return Err(Invalid("incomplete grid"));
        }
        crate::encoder::grid::assemble_tiled(
            &self.tiles,
            self.size,
            self.input.association(),
            fields,
        )
    }

    /// Assemble the coded tiles with ordered crop, rotation and mirror
    /// properties. Pass an empty child list or one slice per tile in
    /// row-major order, regardless of submission order. Child operations
    /// apply to the entire padded tile before clipping to the canvas.
    /// All children must retain a common size and sampling and still
    /// cover the canvas with the original row and column counts.
    ///
    /// Canvas operations apply after assembly. Coverage receives exactly
    /// the same operations as colour. This method does not re-encode or
    /// consume any tile, so the same grid can be written with other views.
    pub fn finish_with_transforms(
        &self,
        canvas: &[GridTransform],
        children: &[&[GridTransform]],
    ) -> Result<Vec<u8>, EncodeError> {
        if self.remaining != 0 {
            return Err(Invalid("incomplete grid"));
        }
        assemble_with_transforms(
            &self.tiles,
            self.size,
            self.input.association(),
            canvas,
            children,
        )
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

    #[test]
    fn p182_tiled_and_grid_share_partial_independent_masks() {
        let size = (123, 119);
        for (format, bits) in [
            (Format::I444, 10),
            (Format::I444p10, 12),
            (Format::I444p12, 10),
        ] {
            let mut grid =
                GridEncoder::new_planar_with_alpha(size.0, size.1, format, bits, true, options())
                    .unwrap();
            assert!(grid.finish_tiled(Default::default()).is_err());
            let source = |x: u32, y: u32| ((x * 23 + y * 11) % (1 << bits)) as u16;
            let raster = |left: u32, top: u32, w: u32, h: u32| {
                let mut image = AlphaImage {
                    color: PlanarImage {
                        width: w,
                        height: h,
                        format,
                        source_color: heif_pixels::ENCODE_COLOR,
                        bytes: vec![],
                    },
                    alpha: vec![],
                    alpha_bit_depth: bits,
                    premultiplied: true,
                };
                for c in 0..3 {
                    for y in top..top + h {
                        for x in left..left + w {
                            let a = source(x, y);
                            if c == 0 {
                                image.alpha.extend(a.to_le_bytes());
                            }
                            let v = (((x * 9 + y * 3 + c * 55) % 256) << (format.bit_depth() - 8))
                                as u16;
                            image
                                .color
                                .bytes
                                .extend_from_slice(&v.to_le_bytes()[..format.bytes_per_sample()]);
                        }
                    }
                }
                image
            };
            for (x, y) in [(1, 1), (0, 0), (1, 0), (0, 1)] {
                let (w, h) = grid.tile_dimensions(x, y).unwrap();
                grid.add_planar_tile_with_alpha(x, y, &raster(64 * x, 64 * y, w, h))
                    .unwrap();
            }
            let file = grid.finish().unwrap();
            let expected = raster(0, 0, size.0, size.1);
            assert!(file == crate::encode_grid_planar_with_alpha(&expected, options()).unwrap());
            let decoded = crate::decode_planar_with_alpha(&file).unwrap();
            assert!(decoded.alpha == expected.alpha);
            assert!(decoded.color.bytes == expected.color.bytes);
            let tili = grid.finish_tiled(Default::default()).unwrap();
            assert!(
                tili == crate::encode_tiled_planar_with_alpha(
                    &expected,
                    GridEncodeOptions {
                        threads: 2,
                        tile_workers: 2,
                        ..options()
                    },
                    Default::default()
                )
                .unwrap()
            );
            let opaque =
                crate::encode_tiled_planar(&expected.color, options(), Default::default()).unwrap();
            let opaque = heif_core::ImageIndex::parse(&opaque).unwrap();
            assert_eq!(opaque.alpha_image_id(opaque.primary_id()).unwrap(), None);
            let index = heif_core::ImageIndex::parse(&tili).unwrap();
            let primary = index.primary_id();
            let aux = index.alpha_image_id(primary).unwrap().unwrap();
            for id in [primary, aux] {
                let layout = index.tiled_layout(id).unwrap();
                assert_eq!(layout.visible_tile_size(1, 1).unwrap(), (59, 55));
            }
            if let Some(dir) = std::env::var_os("HEIF_P18_GRID_OUTPUT") {
                let codec = if cfg!(heif_av1) { "avif" } else { "heic" };
                for (label, packet) in [("grid", file), ("tili", tili)] {
                    let name = format!("{label}-{}-{bits}.{codec}", format.bit_depth());
                    std::fs::write(std::path::Path::new(&dir).join(name), packet).unwrap();
                }
            }
        }
    }
}
