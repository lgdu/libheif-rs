// SPDX-License-Identifier: LGPL-3.0-or-later
//! Experimental `tili` stores a directory and independent coded packets
//! in one item. There are no child item IDs, unlike a derived `grid`.
use super::{
    Associations, Error, ImageIndex, MAX_ITEM_BYTES, MAX_PROPERTIES, PrimaryItem, Reader, Result,
    children, grid::GridProperties,
};
use std::borrow::Cow;

const OFFSET_BYTES: [usize; 4] = [4, 5, 6, 8];
const SIZE_BYTES: [usize; 4] = [0, 3, 4, 8];

/// An experimental tiling with up to eight additional axes. The tile template contains the
/// shared codec configuration and dimensions, without a bitstream.
#[derive(Debug)]
pub struct TiledLayout<'a> {
    pub width: u32,
    pub height: u32,
    pub display_size: (u32, u32),
    pub columns: u32,
    pub rows: u32,
    /// Sizes of the extra axes in directory order, fastest first.
    pub extra_dimensions: Vec<u32>,
    pub template: PrimaryItem<'a>,
    pub offset_bits: u8,
    pub size_bits: u8,
    pub sequential: bool,
}

fn flags(offset: u8, size: u8, sequential: bool) -> Result<u8> {
    let find = |list: &[usize], bits| {
        list.iter()
            .position(|&v| v * 8 == usize::from(bits))
            .ok_or(Error::Invalid("tili field width"))
    };
    if size == 0 && !sequential {
        return Err(Error::Unsupported("unordered tili without sizes"));
    }
    Ok(
        (find(&OFFSET_BYTES, offset)? | find(&SIZE_BYTES, size)? << 2) as u8
            | u8::from(sequential) << 4,
    )
}

fn count(columns: u32, rows: u32, extra: &[u32]) -> Result<u32> {
    if extra.len() > 8 {
        return Err(Error::Limit);
    }
    [columns, rows]
        .iter()
        .chain(extra)
        .try_fold(1u32, |n, &size| {
            if size == 0 {
                return Err(Error::Invalid("tili zero dimension"));
            }
            n.checked_mul(size)
                .filter(|v| *v <= 4096 * 4096)
                .ok_or(Error::Limit)
        })
}

impl TiledLayout<'_> {
    /// Visible width and height in storage coordinates. The coded packet
    /// covers the entire tile, including right and bottom edge extension.
    pub fn visible_tile_size(&self, column: u32, row: u32) -> Result<(u32, u32)> {
        let axis = |extent: u32, tile: u32, i: u32| {
            i.checked_mul(tile)
                .and_then(|n| extent.checked_sub(n))
                .map(|n| n.min(tile))
                .filter(|&n| n > 0)
                .ok_or(Error::Invalid("tili coordinates"))
        };
        Ok((
            axis(self.width, self.template.width, column)?,
            axis(self.height, self.template.height, row)?,
        ))
    }

    /// Total number of directory entries across all planes.
    pub fn tile_count(&self) -> Result<u32> {
        count(self.columns, self.rows, &self.extra_dimensions)
    }

    /// Number of directory entries for a proposed shape, including all
    /// slices. Enforce the same limits when reading and writing.
    pub fn entry_count(columns: u32, rows: u32, dimensions: &[u32]) -> Result<u32> {
        count(columns, rows, dimensions)
    }

    /// Directory index in storage order. X is fastest, followed by Y,
    /// then the extra coordinates in the order recorded in tilC.
    pub fn entry_index(
        columns: u32,
        rows: u32,
        dimensions: &[u32],
        x: u32,
        y: u32,
        coordinates: &[u32],
    ) -> Result<u32> {
        count(columns, rows, dimensions)?;
        if coordinates.len() != dimensions.len() || x >= columns || y >= rows {
            return Err(Error::Invalid("tili coordinates"));
        }
        let mut plane = 0;
        for (&coordinate, &size) in coordinates.iter().zip(dimensions).rev() {
            if coordinate >= size {
                return Err(Error::Invalid("tili coordinates"));
            }
            plane = plane * size + coordinate;
        }
        Ok((plane * rows + y) * columns + x)
    }

    fn position(&self, x: u32, y: u32, extra: Option<&[u32]>) -> Result<u32> {
        let dimensions = &self.extra_dimensions;
        let zeros = [0; 8];
        Self::entry_index(
            self.columns,
            self.rows,
            dimensions,
            x,
            y,
            extra.unwrap_or(zeros.get(..dimensions.len()).ok_or(Error::Limit)?),
        )
    }

    pub(super) fn range(&self, data: &[u8], position: u32) -> Result<std::ops::Range<usize>> {
        let count = self.tile_count()? as usize;
        let pos = position as usize;
        if pos >= count {
            return Err(Error::Invalid("tili coordinates"));
        }
        let off = usize::from(self.offset_bits / 8);
        let size = usize::from(self.size_bits / 8);
        let stride = off + size;
        let directory = count.checked_mul(stride).ok_or(Error::Limit)?;
        let table = data.get(..directory).ok_or(Error::Truncated)?;
        let mut entry = Reader(&table[pos * stride..]);
        let start = entry.uint(off)?;
        let end = if size != 0 {
            start.checked_add(entry.uint(size)?).ok_or(Error::Limit)?
        } else if pos + 1 < count {
            entry.uint(off)?
        } else {
            data.len()
        };
        if start < directory || end <= start || end > data.len() {
            return Err(Error::Invalid("tili packet extent"));
        }
        Ok(start..end)
    }
}

impl<'a> ImageIndex<'a> {
    /// Inspect an AV1 or HEVC tiled item without reading its offset table.
    /// Supports the 1.23.7 template format and version 1 legacy properties.
    pub fn tiled_layout(&self, id: u32) -> Result<TiledLayout<'a>> {
        let layout = self.tile_plane(id)?;
        let alpha = self.alpha_image_id(id)?;
        if self.auxiliary_images(id).any(|child| Some(child) != alpha) {
            return Err(Error::Unsupported("non-alpha tiled auxiliary"));
        }
        if let Some(child) = alpha {
            // Read the single child directly, without recursing into its
            // references. alpha_image_id already ruled out nested auxiliaries.
            let mask = self.tile_plane(child)?;
            let shape = |l: &TiledLayout<'_>| {
                (
                    l.width,
                    l.height,
                    l.template.kind,
                    l.template.width,
                    l.template.height,
                )
            };
            let transforms = |entry| -> Result<Vec<_>> {
                Ok(self
                    .associated_properties(entry)?
                    .into_iter()
                    .filter(|p| matches!(&p.kind, b"irot" | b"imir" | b"clap"))
                    .map(|p| (p.kind, p.payload))
                    .collect())
            };
            let mono = match &mask.template.kind {
                b"av01" => mask.template.av1_config.is_some_and(|v| v[2] & 0x10 != 0),
                b"hvc1" => mask.template.hevc_config.is_some_and(|v| v[16] & 3 == 0),
                _ => false,
            };
            if !mono
                || mask.template.pixel_depths.is_some_and(|p| p.len() != 1)
                || shape(&layout) != shape(&mask)
                || layout.extra_dimensions != mask.extra_dimensions
                || transforms(id)? != transforms(child)?
            {
                return Err(Error::Invalid("tili alpha layout"));
            }
        }
        Ok(layout)
    }

    fn tile_plane(&self, id: u32) -> Result<TiledLayout<'a>> {
        let info = self.item(id).ok_or(Error::Missing("tiled image"))?;
        if info.protected || &info.kind != b"tili" {
            return Err(Error::Unsupported("tiled item type"));
        }
        if self
            .references()
            .any(|edge| edge.from == id && matches!(&edge.kind, b"base" | b"dimg"))
        {
            return Err(Error::Unsupported("dependent tiled image"));
        }
        let mut outer = GridProperties::default();
        let canvas = PrimaryItem::from_properties(self.meta, id, info.kind, Some(&mut outer))?;
        let display_size = super::grid::presented(
            (canvas.width, canvas.height),
            &outer.orientation,
            outer.crop_index,
            canvas.clean_aperture,
        )?;
        let props = self.associated_properties(id)?;
        let mut configs = props.iter().filter(|p| &p.kind == b"tilC");
        let mut r = Reader(configs.next().ok_or(Error::Missing("tilC"))?.payload);
        if configs.next().is_some() {
            return Err(Error::Invalid("duplicate tilC"));
        }
        let (version, field) = r.full(1, 31)?;
        let offset_bits = (8 * OFFSET_BYTES[field & 3]) as u8;
        let size_bits = (8 * SIZE_BYTES[(field >> 2) & 3]) as u8;
        let sequential = field & 16 != 0;
        flags(offset_bits, size_bits, sequential)?;
        let (width, height) = (r.uint(4)? as u32, r.uint(4)? as u32);
        if width == 0 || height == 0 {
            return Err(Error::Invalid("tili tile dimensions"));
        }
        let codec = r.fourcc()?;
        if !matches!(&codec, b"hvc1" | b"av01") {
            return Err(Error::Unsupported("tili codec"));
        }
        let axes = r.uint(1)?;
        if axes > 8 {
            return Err(Error::Limit);
        }
        let mut extra_dimensions = Vec::with_capacity(axes);
        for _ in 0..axes {
            extra_dimensions.push(r.uint(4)? as u32);
        }
        let mut tile = PrimaryItem::empty(id, codec);
        if version == 0 {
            let count = r.uint(1)?;
            if count > MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            let mut children_found = Vec::with_capacity(count);
            for child in children(r.0) {
                let child = child?;
                if children_found.len() == count
                    || !matches!(
                        &child.kind,
                        b"av1C" | b"hvcC" | b"pixi" | b"colr" | b"pasp" | b"clli" | b"mdcv"
                    )
                {
                    return Err(Error::Unsupported("tili tile property"));
                }
                children_found.push(Some(child));
            }
            if children_found.len() != count {
                return Err(Error::Invalid("tili property count"));
            }
            // The same validation as regular item properties, but tilC
            // carries the tile dimensions instead of an ispe child.
            let fields: Vec<_> = (1..=count as u8).collect();
            tile.parse_properties(
                &Associations {
                    props: &children_found,
                    fields: &fields,
                    bytes: 1,
                },
                None,
            )?;
        } else {
            r.end()?;
            tile.av1_config = canvas.av1_config;
            tile.hevc_config = canvas.hevc_config;
        }
        match (&codec, tile.av1_config, tile.hevc_config) {
            (b"av01", Some([0x81, _, _, _, ..]), None) => {}
            (b"hvc1", None, Some(cfg)) if cfg.len() >= 23 && cfg[0] == 1 => {}
            _ => return Err(Error::Invalid("tili codec configuration")),
        }
        tile.color = canvas.color.or(tile.color);
        tile.pixel_depths = tile.pixel_depths.or(canvas.pixel_depths);
        tile.width = width;
        tile.height = height;
        let columns = canvas.width.div_ceil(width);
        let rows = canvas.height.div_ceil(height);
        count(columns, rows, &extra_dimensions)?;
        Ok(TiledLayout {
            width: canvas.width,
            height: canvas.height,
            display_size,
            columns,
            rows,
            extra_dimensions,
            offset_bits,
            size_bits,
            sequential,
            template: tile,
        })
    }

    /// Select one coded tile by its stored zero-based coordinates. The
    /// result retains the parent item ID. Contiguous packets borrow input.
    /// As in libheif, two coordinates select the first plane of a volume.
    pub fn tiled_item(&self, id: u32, column: u32, row: u32) -> Result<PrimaryItem<'a>> {
        self.select_tile(id, column, row, None)
    }

    /// Select one packet using all stored axes. The first extra dimension
    /// advances after one complete two-dimensional tile plane.
    pub fn tiled_item_at(
        &self,
        id: u32,
        column: u32,
        row: u32,
        extra: &[u32],
    ) -> Result<PrimaryItem<'a>> {
        self.select_tile(id, column, row, Some(extra))
    }

    fn select_tile(
        &self,
        id: u32,
        column: u32,
        row: u32,
        extra: Option<&[u32]>,
    ) -> Result<PrimaryItem<'a>> {
        let mut layout = self.tiled_layout(id)?;
        let pos = layout.position(column, row, extra)?;
        let data = self.raw_item_data(id, MAX_ITEM_BYTES)?;
        let range = layout.range(&data, pos)?;
        layout.template.data = match data {
            Cow::Borrowed(data) => Cow::Borrowed(&data[range]),
            Cow::Owned(mut data) => {
                let n = range.len();
                data.copy_within(range, 0);
                data.truncate(n);
                Cow::Owned(data)
            }
        };
        Ok(layout.template)
    }
}

/// Bit widths used by a tiled item's offset directory. Packets are written
/// in row-major order. Omitted sizes require sequential offsets.
#[derive(Clone, Copy, Debug)]
pub struct TiledFields {
    pub offset_bits: u8,
    pub size_bits: u8,
    pub sequential: bool,
}

impl Default for TiledFields {
    fn default() -> Self {
        Self {
            offset_bits: 40,
            size_bits: 24,
            sequential: true,
        }
    }
}

impl TiledFields {
    // Used by both fresh muxing and in-place directory reconstruction.
    pub(crate) fn append_packet(
        self,
        data: &mut Vec<u8>,
        cursor: &mut usize,
        packet: &[u8],
        budget: usize,
    ) -> Result<()> {
        if data.len().checked_add(packet.len()).ok_or(Error::Limit)? > budget {
            return Err(Error::Limit);
        }
        for (n, bits) in [
            (data.len(), self.offset_bits),
            (packet.len(), self.size_bits),
        ] {
            if bits == 0 {
                continue;
            }
            if (n as u64).checked_shr(bits.into()).is_some_and(|v| v != 0) {
                return Err(Error::Limit);
            }
            let count = usize::from(bits / 8);
            data[*cursor..*cursor + count].copy_from_slice(&(n as u64).to_be_bytes()[8 - count..]);
            *cursor += count;
        }
        data.try_reserve(packet.len()).map_err(|_| Error::Limit)?;
        data.extend_from_slice(packet);
        Ok(())
    }

    pub fn validate(self) -> Result<()> {
        flags(self.offset_bits, self.size_bits, self.sequential).map(|_| ())
    }
    pub(crate) fn bits(self) -> Result<u8> {
        flags(self.offset_bits, self.size_bits, self.sequential)
    }
}
