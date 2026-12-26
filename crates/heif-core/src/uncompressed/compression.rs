// SPDX-License-Identifier: LGPL-3.0-or-later
//! Generic compression (cmpC and icef). The layout determines the expansion
//! bound before any compressed data is passed to a decompressor.
use super::*;
use crate::TextCompression as Stream;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Compression {
    Deflate,
    Zlib,
    Brotli,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Units {
    Image = 0,
    Tile = 2,
    Row = 3,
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
        if self != Self::Image && l.interleave == Interleave::TileComponent {
            return Err(Error::Unsupported("compressed tile-component layout"));
        }
        let count = match self {
            Self::Image => 1,
            Self::Tile => tiles,
            Self::Row => {
                // Upstream's rgb_generic_compressed_zlib_rows.heif cuts
                // planar RGB into h equal byte runs in storage order. A
                // unit need not span the same y coordinate in each plane.
                if l.sampling != Sampling::Full || l.tile_align != 0 {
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

impl PrimaryItem<'_> {
    pub(super) fn uncompressed_data<'a>(
        &'a self,
        l: &Layout,
        tile: Option<usize>,
    ) -> Result<std::borrow::Cow<'a, [u8]>> {
        use std::borrow::Cow;
        let Some(cmp) = self.cmp_c else {
            if self.icef.is_some() {
                return Err(Error::Missing("cmpC"));
            }
            return Ok(Cow::Borrowed(&self.data));
        };
        let mut r = Reader(cmp);
        r.full(0, 0)?;
        let codec = match &r.fourcc()? {
            b"zlib" => Compression::Zlib,
            b"defl" => Compression::Deflate,
            b"brot" => Compression::Brotli,
            _ => return Err(Error::Unsupported("cmpC codec")),
        }
        .codec()
        .1;
        let units = match r.uint(1)? {
            0 => Units::Image,
            2 => Units::Tile,
            3 => Units::Row,
            _ => return Err(Error::Unsupported("cmpC units")),
        };
        r.end()?;
        let (count, size) = units.sizes(l, self.width, self.height)?;
        let range = if let Some(t) = tile {
            let tiles = (l.columns * l.rows) as usize;
            if t >= tiles || (units == Units::Image && tiles > 1) {
                return Err(Error::Unsupported("no independently compressed tile"));
            }
            let per_tile = count / tiles;
            t * per_tile..(t + 1) * per_tile
        } else {
            0..count
        };
        let mut r = Reader(self.icef.unwrap_or_default());
        let mut fields = None;
        if self.icef.is_some() {
            r.full(0, 0)?;
            let code = r.uint(1)?;
            let offset = *([0, 2, 3, 4, 8].get(code >> 5).ok_or(BAD)?);
            let len = *([1, 2, 3, 4, 8].get((code >> 2) & 7).ok_or(BAD)?);
            if code & 3 != 0 {
                return Err(BAD);
            }
            let n = r.uint(4)?;
            if n == count {
                fields = Some((offset, len))
            } else if n != 0 || units != Units::Image {
                return Err(Error::Invalid("icef unit count"));
            }
        } else if units != Units::Image {
            return Err(Error::Missing("icef"));
        }
        let mut out = Vec::new();
        let mut pos = 0usize;
        for index in 0..count {
            let len = if let Some((offset, width)) = fields {
                if offset != 0 && r.uint(offset)? != pos {
                    return Err(Error::Unsupported("non-contiguous icef offsets"));
                }
                r.uint(width)?
            } else {
                self.data.len()
            };
            let end = pos.checked_add(len).ok_or(Error::Limit)?;
            let coded = self.data.get(pos..end).ok_or(Error::Truncated)?;
            if coded.is_empty() {
                return Err(BAD);
            }
            pos = end;
            if !range.contains(&index) {
                continue;
            }
            let decoded = codec.unpack(coded, size)?;
            if decoded.len() != size {
                return Err(Error::Invalid("compressed unit length"));
            }
            if range.len() == 1 {
                out = decoded
            } else {
                out.try_reserve(size).map_err(|_| Error::Limit)?;
                out.extend_from_slice(&decoded)
            }
        }
        r.end()?;
        if pos != self.data.len() {
            return Err(Error::Invalid("icef trailing data"));
        }
        Ok(Cow::Owned(out))
    }
}
