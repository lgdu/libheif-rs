// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generic compression (cmpC and icef). The layout determines the expansion
//! bound before any compressed data is passed to a decompressor.
use super::boxes::CompressedUnit;
use super::*;
use crate::TextCompression as Stream;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Compression {
    Deflate,
    Zlib,
    Brotli,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Units {
    /// One stream for the complete item.
    Image = 0,
    Tile = 2,
    Row = 3,
    /// One independently compressed byte-aligned interleaved pixel.
    Pixel = 4,
}
impl Compression {
    fn codec(self) -> (&'static [u8; 4], Stream) {
        match self {
            Self::Deflate => (b"defl", Stream::Deflate),
            Self::Zlib => (b"zlib", Stream::Zlib),
            Self::Brotli => (b"brot", Stream::Brotli),
        }
    }
}
impl Units {
    fn sizes(self, l: &Layout, w: u32, h: u32) -> Result<(usize, usize)> {
        let size = l.packet_size(w, h)?;
        let tiles = (l.columns * l.rows) as usize;
        if self == Self::Row && l.interleave == Interleave::TileComponent {
            return Err(Error::Unsupported("compressed tile-component layout"));
        }
        let count = match self {
            Self::Image => 1,
            Self::Tile => tiles,
            Self::Pixel => {
                if l.interleave != Interleave::Pixel
                    || (l.block_size != 0 && l.shared_pixel_block()?)
                    || l.row_align != 0
                    || l.tile_align != 0
                    || (l.pixel_size == 0
                        && l.block_size == 0
                        && l.components
                            .iter()
                            .any(|c| c.align == 0 && c.depth % 8 != 0))
                {
                    return Err(Error::Unsupported("non-byte-aligned compressed pixels"));
                }
                (w as usize).checked_mul(h as usize).ok_or(Error::Limit)?
            }
            Self::Row => {
                // Upstream's rgb_generic_compressed_zlib_rows.heif cuts
                // planar RGB into h equal byte runs in storage order. A
                // unit need not span the same y coordinate in each plane.
                if (l.sampling != Sampling::Full && l.interleave != Interleave::MultiY)
                    || l.tile_align != 0
                {
                    return Err(Error::Unsupported("subsampled or padded compressed rows"));
                }
                (h as usize)
                    .checked_mul(l.columns as usize)
                    .ok_or(Error::Limit)?
            }
        };
        if count > 65536 {
            return Err(Error::Limit);
        }
        if size % count != 0 {
            return Err(BAD);
        }
        Ok((count, size / count))
    }
}

pub(super) fn pack(
    img: &Image,
    raw: &[u8],
    encoding: Compression,
    units: Units,
) -> Result<(Vec<u8>, Writer)> {
    let (name, codec) = encoding.codec();
    let (count, unit) = units.sizes(&img.layout, img.width, img.height)?;
    let mut props = Writer(Vec::new());
    let cmp = props.start(b"cmpC");
    props.u32(0);
    props.0.extend_from_slice(name);
    props.0.push(units as u8);
    props.end(cmp);
    let index = if units != Units::Image {
        let pos = props.start(b"icef");
        props.u32(0);
        props.0.push(3 << 2); // implied offsets and four-byte sizes
        props.u32(count as u32);
        Some(pos)
    } else {
        None
    };
    let mut data = Vec::new();
    for slice in raw.chunks_exact(unit) {
        let compressed = codec.pack(slice)?;
        if compressed.len() > MAX_BYTES - data.len() {
            return Err(Error::Limit);
        }
        if index.is_some() {
            props.u32(compressed.len() as u32)
        }
        data.try_reserve(compressed.len())
            .map_err(|_| Error::Limit)?;
        data.extend_from_slice(&compressed);
    }
    if let Some(pos) = index {
        props.end(pos)
    }
    Ok((data, props))
}

/// A validated index. The directory is checked in full, but a tile read
/// never submits the compressed bytes of a neighbouring tile to a codec.
pub(super) struct Directory {
    codec: Stream,
    units: Vec<CompressedUnit>,
    per_tile: Option<usize>,
}

impl Directory {
    pub(super) fn parse(
        item: &PrimaryItem<'_>,
        columns: u32,
        rows: u32,
        interleave: Interleave,
    ) -> Result<Option<Self>> {
        let Some(cmp) = item.cmp_c else {
            if item.icef.is_some() {
                return Err(Error::Missing("cmpC"));
            }
            return Ok(None);
        };
        let mut r = Reader(cmp);
        r.full(0, 0)?;
        let codec = match &r.fourcc()? {
            b"zlib" => Stream::Zlib,
            b"defl" => Stream::Deflate,
            b"brot" => Stream::Brotli,
            _ => return Err(Error::Unsupported("cmpC codec")),
        };
        let kind = r.uint(1)?;
        r.end()?;
        if kind > 4 {
            return Err(Error::Unsupported("cmpC units"));
        }
        let mut units = if let Some(bytes) = item.icef {
            let mut r = Reader(bytes);
            r.full(0, 0)?;
            let units = super::boxes::read_units(&mut r)?;
            r.end()?;
            units
        } else {
            Vec::new()
        };
        let tiles = u64::from(columns) * u64::from(rows);
        // ISO 23001-17 names rows and pixels but a planar stream may
        // count a row of a single channel or a row of all channels.
        // Only group units if contiguous tiles can partition them evenly.
        let per_tile = match kind {
            2 if item.icef.is_some() => {
                if units.len() as u64 != tiles {
                    return Err(Error::Invalid("icef unit count"));
                }
                Some(1)
            }
            3 | 4
                if interleave != Interleave::TileComponent
                    && !units.is_empty()
                    && units.len() as u64 % tiles == 0 =>
            {
                Some(units.len() / tiles as usize)
            }
            _ => None,
        };
        if units.is_empty() {
            if item.icef.is_some() && kind != 0 {
                return Err(Error::Invalid("icef unit count"));
            }
            units.push(CompressedUnit {
                offset: 0,
                size: item.data.len() as u64,
            });
        }
        check_extents(&units, item.data.len() as u64)?;
        Ok(Some(Self {
            codec,
            units,
            per_tile,
        }))
    }

    pub(super) fn independent(&self) -> bool {
        self.per_tile.is_some()
    }

    pub(super) fn selected(&self, tile: Option<usize>) -> Result<&[CompressedUnit]> {
        let stride = self.per_tile.unwrap_or(self.units.len());
        match tile {
            Some(i) if i < self.units.len() / stride => {
                Ok(&self.units[i * stride..(i + 1) * stride])
            }
            Some(_) => Err(Error::Invalid("uncompressed tile index")),
            None => Ok(&self.units),
        }
    }

    /// The expansion bound applies independently to each tile, or to the
    /// entire item for units spanning several tiles. The input range callback
    /// is invoked exactly once per selected unit, after validating the index.
    pub(super) fn expand<'a>(
        &self,
        tile: Option<usize>,
        packet: usize,
        mut read: impl FnMut(Range<usize>) -> Result<&'a [u8]>,
    ) -> Result<Vec<u8>> {
        let stride = self.per_tile.unwrap_or(self.units.len());
        let groups = self.units.len() / stride;
        let size = packet / groups;
        let units = self.selected(tile)?;
        let mut out = Vec::new();
        if units.len() > 1 {
            out.try_reserve_exact(size * (units.len() / stride))
                .map_err(|_| Error::Limit)?;
        }
        for group in units.chunks_exact(stride) {
            let end = out.len() + size;
            for unit in group {
                // Both endpoints were checked against item.data.len().
                let data = read(unit.offset as usize..(unit.offset + unit.size) as usize)?;
                let room = end - out.len();
                // Allow a single sentinel byte to distinguish an overlong
                // stream from a short stream without unbounded expansion.
                let bytes = self.codec.unpack(data, room + 1)?;
                if bytes.len() > room {
                    return Err(Error::Invalid("compressed unit length"));
                }
                if units.len() == 1 {
                    out = bytes;
                } else {
                    out.extend_from_slice(&bytes);
                }
            }
            if out.len() != end {
                return Err(Error::Truncated);
            }
        }
        Ok(out)
    }
}

// The directory is indexed by logical tile. A writer may submit those
// tiles in any order. Validate coverage in physical order without changing
// the indices used for decode_uncompressed_tile.
fn check_extents(units: &[CompressedUnit], len: u64) -> Result<()> {
    let mut physical;
    let ordered = if units.is_sorted_by_key(|v| v.offset) {
        units
    } else {
        physical = units.to_vec();
        physical.sort_unstable_by_key(|v| v.offset);
        &physical
    };
    let mut pos = 0;
    for unit in ordered {
        if unit.offset != pos || unit.size == 0 {
            return Err(Error::Invalid("icef gap or overlap"));
        }
        pos = pos.checked_add(unit.size).ok_or(Error::Limit)?;
        if pos > len {
            return Err(Error::Truncated);
        }
    }
    if pos != len {
        return Err(Error::Invalid("icef trailing data"));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_physical_order_still_requires_exact_coverage() {
        let unit = |offset, size| CompressedUnit { offset, size };
        let logical = [unit(4, 3), unit(0, 4)];
        check_extents(&logical, 7).unwrap();
        assert_eq!(logical[0].offset, 4);
        for bad in [
            unit(3, 4),
            unit(5, 2),
            unit(4, 0),
            unit(4, 4),
            unit(4, u64::MAX),
        ] {
            assert!(check_extents(&[bad, logical[1]], 7).is_err());
        }
    }
}
