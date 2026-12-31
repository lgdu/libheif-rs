// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{Grid, ImageIndex};

/// A grid of unci items. The first successful tile read establishes the
/// component contract for subsequent reads, even in reverse order.
pub struct GridReader<'a> {
    grid: Grid<'a>,
    size: (u32, u32),
    first: Layout,
    selected: Option<Layout>,
}

/// Diagnostic output from [GridReader::decode_recovering].
#[derive(Debug)]
pub struct GridOutput {
    pub image: Image,
    /// Coordinates of short, uncompressed tiles left at the canvas defaults.
    pub missing: Vec<(u32, u32)>,
    /// Signed, float, complex and over-64-bit alpha have no standard opaque fill.
    pub alpha_without_opaque_value: bool,
}

impl Layout {
    /// Compare decoded grid components, ignoring packet packing and padding.
    /// Useful when independent tile reads cannot keep a borrowed GridReader alive.
    pub fn check_grid_tile(&self, other: &Layout) -> Result<()> {
        if self.sampling != other.sampling || self.pattern != other.pattern {
            return Err(Error::Invalid("grid tile chroma format"));
        }
        if self.components.len() != other.components.len() {
            return Err(Error::Invalid("grid tile components"));
        }
        for (x, y) in self.components.iter().zip(&other.components) {
            if (x.kind, &x.uri) != (y.kind, &y.uri) {
                return Err(Error::Invalid("grid tile chroma format"));
            }
            // libheif compares the component datatype before its bit count.
            // Complex samples can differ in both at once.
            if x.format != y.format {
                return Err(Error::Invalid("grid tile components"));
            }
            if x.depth != y.depth {
                return Err(Error::Invalid("grid tile pixel depth"));
            }
        }
        Ok(())
    }
}

impl<'a> GridReader<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        Self::from_index(&ImageIndex::parse(file)?)
    }
    pub(super) fn from_index(index: &ImageIndex<'a>) -> Result<Self> {
        let grid = index.uncompressed_grid()?;
        if grid.has_auxiliary || !grid.orientation.is_empty() || grid.clean_aperture.is_some() {
            return Err(Error::Unsupported(
                "uncompressed grid transforms or auxiliary images",
            ));
        }
        let tile = grid.tiles.first().ok_or(Error::Missing("grid tile"))?;
        let size = (tile.width, tile.height);
        if size.0 == 0
            || size.1 == 0
            || grid.width.div_ceil(size.0) > grid.columns
            || grid.height.div_ceil(size.1) > grid.rows
        {
            return Err(Error::Invalid("grid tile coverage"));
        }
        let first = tile.uncompressed_layout()?;
        Ok(Self {
            grid,
            size,
            first,
            selected: None,
        })
    }
    /// IDs follow the first tile's component order, including repeated
    /// private URIs. Each selected tile is checked against this layout.
    pub fn component_descriptions(&self) -> Result<components::Components> {
        self.first
            .component_descriptions(self.grid.width, self.grid.height)
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.grid.width, self.grid.height)
    }
    pub fn tile_size(&self) -> (u32, u32) {
        self.size
    }
    /// Includes cells outside the visible canvas.
    pub fn tiling(&self) -> (u32, u32) {
        (self.grid.columns, self.grid.rows)
    }
    fn tile(&self, x: u32, y: u32) -> Result<(&PrimaryItem<'a>, Layout)> {
        let tile = self
            .grid
            .tile(x, y)
            .ok_or(Error::Invalid("grid tile index"))?;
        if (tile.width, tile.height) != self.size {
            return Err(Error::Invalid("inconsistent grid tiles"));
        }
        let layout = tile.uncompressed_layout()?;
        // A handle's advertised luma depth is known before the first read.
        if self.first.is_monochrome()
            && layout.is_monochrome()
            && self.first.components[0].depth != layout.components[0].depth
        {
            return Err(Error::Invalid("grid tile pixel depth"));
        }
        if let Some(expected) = &self.selected {
            expected.check_grid_tile(&layout)?;
        }
        Ok((tile, layout))
    }
    /// Native format established by the first decoded tile, including
    /// one read before a subsequent tile failed during a full decode.
    pub fn selected_layout(&self) -> Option<&Layout> {
        self.selected.as_ref()
    }

    pub fn decode_tile(&mut self, x: u32, y: u32) -> Result<Image> {
        let (tile, layout) = self.tile(x, y)?;
        let image = tile.decode_uncompressed()?;
        if self.selected.is_none() {
            self.selected = Some(layout);
        }
        Ok(image)
    }
    /// Fail on any visible tile that is missing or cannot be decoded.
    pub fn decode(&mut self) -> Result<Image> {
        Ok(self.decode_with_diagnostics(false)?.image)
    }
    /// Like the upstream non-strict path, permit short uncompressed payloads
    /// only. Structural errors and incompatible formats remain fatal.
    pub fn decode_recovering(&mut self) -> Result<GridOutput> {
        self.decode_with_diagnostics(true)
    }
    /// Collect alpha warnings even for a strict decode. Set `recover` to
    /// allow short, uncompressed tile payloads as in [Self::decode_recovering].
    pub fn decode_with_diagnostics(&mut self, recover: bool) -> Result<GridOutput> {
        let (tw, th) = self.size;
        let (w, h) = self.dimensions();
        let columns = w.div_ceil(tw);
        let rows = h.div_ceil(th);
        // The output is a new planar image, independent of each tile's
        // bit packing, internal tiling and storage padding.
        let mut layout = Layout::new(self.first.components.clone(), Interleave::Component);
        layout.sampling = self.first.sampling;
        layout.pattern = self.first.pattern.clone();
        for c in &mut layout.components {
            c.align = 0;
        }
        let dx = match layout.sampling {
            Sampling::Full => 1,
            Sampling::Yuv411 => 4,
            Sampling::Yuv422 | Sampling::Yuv420 => 2,
        };
        if (columns > 1 && tw % dx != 0)
            || (rows > 1 && layout.sampling == Sampling::Yuv420 && th % 2 != 0)
        {
            return Err(Error::Unsupported("unaligned grid chroma"));
        }
        let mut image = layout.blank(w, h)?;
        image.color = self.grid.color.or(self.grid.tiles[0].color);
        let mut warning = false;
        for (plane, c) in image.planes.iter_mut().zip(&layout.components) {
            if c.kind == kind::ALPHA {
                if c.format != SampleFormat::Unsigned || c.depth > 64 {
                    warning = true;
                } else if recover {
                    let value = (u128::MAX >> (128 - c.depth)).to_le_bytes();
                    for p in plane.chunks_exact_mut(c.bytes()) {
                        p.copy_from_slice(&value[..c.bytes()]);
                    }
                }
            }
        }
        let mut missing = Vec::new();
        for y in 0..rows {
            for x in 0..columns {
                let (tile, config) = self.tile(x, y)?;
                self.first.check_grid_tile(&config)?;
                if recover
                    && tile.cmp_c.is_none()
                    && tile.icef.is_none()
                    && tile.data.len() < config.packet_size(tw, th)?
                {
                    missing.push((x, y));
                    continue;
                }
                let source = tile.decode_uncompressed()?;
                if self.selected.is_none() {
                    self.selected = Some(config);
                }
                for (i, c) in layout.components.iter().enumerate() {
                    let (pw, ph) = layout.dimensions(i, w, h)?;
                    let (sw, sh) = layout.dimensions(i, tw, th)?;
                    let dx = x.checked_mul(sw).ok_or(Error::Limit)?;
                    let dy = y.checked_mul(sh).ok_or(Error::Limit)?;
                    let width = sw.min(pw.checked_sub(dx).ok_or(BAD)?) as usize * c.bytes();
                    let height = sh.min(ph.checked_sub(dy).ok_or(BAD)?);
                    for line in 0..height {
                        let start = ((dy + line) as usize * pw as usize + dx as usize) * c.bytes();
                        let src = line as usize * sw as usize * c.bytes();
                        image.planes[i][start..start + width]
                            .copy_from_slice(&source.planes[i][src..src + width]);
                    }
                }
            }
        }
        if self.selected.is_none() {
            self.selected = Some(self.first.clone());
        }
        Ok(GridOutput {
            image,
            missing,
            alpha_without_opaque_value: warning,
        })
    }
}
