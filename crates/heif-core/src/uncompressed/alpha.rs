// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use crate::{ImageIndex, StillEdits};

/// Two independently packed unci items. All tile coordinates are in the
/// stored raster. No color conversion or change of Alpha precision is made.
pub struct AlphaReader<'a> {
    color: PrimaryItem<'a>,
    alpha: PrimaryItem<'a>,
    premultiplied: bool,
}

fn combined(color: Layout, alpha: &Layout) -> Result<Layout> {
    if !alpha.is_monochrome()
        || alpha.components[0].format != SampleFormat::Unsigned
        || color.components.iter().any(|c| c.kind == kind::ALPHA)
        || color.pattern.is_some()
    {
        return Err(Error::Unsupported("uncompressed alpha planes"));
    }
    // Describe the joined dense planes, not the original packet packing.
    let mut joined = Layout::new(color.components, Interleave::Component);
    joined.sampling = color.sampling;
    for c in &mut joined.components {
        c.align = 0;
    }
    joined
        .components
        .push(Component::unsigned(kind::ALPHA, alpha.components[0].depth));
    joined.check()?;
    Ok(joined)
}

impl<'a> AlphaReader<'a> {
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let index = ImageIndex::parse(file)?;
        Self::open(&index, index.primary_id())
    }

    pub fn open(index: &ImageIndex<'a>, id: u32) -> Result<Self> {
        let aux = index
            .alpha_image_id(id)?
            .ok_or(Error::Missing("uncompressed alpha"))?;
        let color = index.resolve(id)?;
        let alpha = index.resolve(aux)?;
        if color.has_transform
            || alpha.has_transform
            || color.auxiliary_type.is_some()
            || alpha.has_auxiliary
            || (color.width, color.height) != (alpha.width, alpha.height)
        {
            return Err(Error::Unsupported("uncompressed alpha geometry or nesting"));
        }
        let pair = Self {
            color,
            alpha,
            premultiplied: index
                .references()
                .any(|r| r.kind == *b"prem" && r.from == id && r.to == aux),
        };
        pair.layout()?;
        Ok(pair)
    }

    pub fn premultiplied(&self) -> bool {
        self.premultiplied
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.color.width, self.color.height)
    }

    /// The color and mask have separate item-relative byte ranges.
    pub fn rasters(&self) -> [PrimaryItem<'_>; 2] {
        [
            self.color.uncompressed_raster(),
            self.alpha.uncompressed_raster(),
        ]
    }

    pub fn layout(&self) -> Result<Layout> {
        let [c, a] = self.rasters();
        combined(c.uncompressed_layout()?, &a.uncompressed_layout()?)
    }

    /// A single tile is addressable only if the grids coincide. The complete
    /// image remains readable when the two items use different grids.
    pub fn tiling(&self) -> Result<(u32, u32)> {
        let [c, a] = self.rasters();
        let dims = c.uncompressed_tiling()?;
        if dims != a.uncompressed_tiling()? {
            return Err(Error::Unsupported("different alpha tiling"));
        }
        Ok(dims)
    }

    pub fn decode_tile(&self, col: u32, row: u32) -> Result<Image> {
        self.tiling()?;
        self.read(Some((col, row)), usize::MAX)
    }

    pub fn decode(&self) -> Result<Image> {
        self.decode_with_byte_budget(usize::MAX)
    }

    /// Apply the same sample-plus-destination budget as
    /// [Image::decode_with_byte_budget]. While decoding Alpha, charge the
    /// still-live color planes, but not the released color sample.
    pub fn decode_with_byte_budget(&self, limit: usize) -> Result<Image> {
        self.read(None, limit)
    }

    fn read(&self, tile: Option<(u32, u32)>, budget: usize) -> Result<Image> {
        let [c, a] = self.rasters();
        let mut color = c.decode_unc(tile, budget, |r| c.data.get(r).ok_or(Error::Truncated))?;
        let remaining = color
            .planes
            .iter()
            .try_fold(budget, |n, p| n.checked_sub(p.len()))
            .ok_or(Error::Limit)?;
        let mut alpha = a.decode_unc(tile, remaining, |r| a.data.get(r).ok_or(Error::Truncated))?;
        if (color.width, color.height) != (alpha.width, alpha.height) || alpha.planes.len() != 1 {
            return Err(BAD);
        }
        color.layout = combined(color.layout, &alpha.layout)?;
        color.layout.plane_bytes(color.width, color.height)?;
        color.planes.append(&mut alpha.planes);
        Ok(color)
    }
}

impl Image {
    /// Write a separate monochrome Alpha item. The two layouts may differ in
    /// bit depth or packing. Tile compression applies independently to each.
    pub fn encode_with_external_alpha(
        &self,
        alpha: &Image,
        premultiplied: bool,
        compression: Option<(Compression, Units)>,
    ) -> Result<Vec<u8>> {
        self.encode_with_alpha_storage(alpha, premultiplied, [compression; 2])
    }

    /// Write color and Alpha with separate storage parameters. The order
    /// is [color, Alpha]. Each item can use its own uncompressed layout,
    /// compression method, unit type and tile dimensions.
    pub fn encode_with_alpha_storage(
        &self,
        alpha: &Image,
        premultiplied: bool,
        storage: [Option<(Compression, Units)>; 2],
    ) -> Result<Vec<u8>> {
        if (self.width, self.height) != (alpha.width, alpha.height) {
            return Err(BAD);
        }
        combined(self.layout.clone(), &alpha.layout)?.plane_bytes(self.width, self.height)?;
        let mut edits = StillEdits::default();
        for ((id, image), compression) in [(1, self), (2, alpha)].into_iter().zip(storage) {
            let bytes = match compression {
                Some((method, units)) => image.encode_compressed(method, units)?,
                None => image.encode()?,
            };
            let index = ImageIndex::parse(&bytes)?;
            let source = index.primary_id();
            edits.add_metadata(
                id,
                *b"unci",
                &[],
                &[],
                index.raw_item_data(source, MAX_BYTES)?.into_owned(),
            )?;
            for p in index.associated_properties(source)? {
                edits.property(
                    id,
                    id,
                    p.kind,
                    p.payload.to_vec(),
                    !matches!(&p.kind, b"ispe" | b"colr"),
                )?;
            }
        }
        edits.write_uncompressed_alpha(premultiplied)
    }
}
