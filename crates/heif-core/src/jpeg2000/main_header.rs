// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Reader, Result, segment};

/// One component in a JPEG 2000 SIZ marker segment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Component {
    pub precision: u8,
    pub signed: bool,
    pub h_separation: u8,
    pub v_separation: u8,
}

/// JPEG 2000 main-header metadata. Coordinates refer to the reference
/// grid, so width and height include any nonzero image origin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MainHeader {
    pub capabilities: u16,
    pub width: u32,
    pub height: u32,
    pub x_origin: u32,
    pub y_origin: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub tile_x_origin: u32,
    pub tile_y_origin: u32,
    pub components: Vec<Component>,
    /// Presence of the Part 15 capability in the initial CAP segment.
    pub high_throughput: bool,
}

const INVALID: Error = Error::Invalid("JPEG 2000 codestream");

pub(super) fn siz<'a>(input: &mut Reader<'a>) -> Result<Reader<'a>> {
    if input.take(4)? != [0xff, 0x4f, 0xff, 0x51] {
        return Err(INVALID);
    }
    let body = segment(input)?;
    // Lsiz = 38 + 3 * Csiz, including Lsiz itself.
    if !(39..=49188).contains(&body.0.len()) {
        return Err(INVALID);
    }
    let count = usize::from(u16::from_be_bytes([body.0[34], body.0[35]]));
    if body.0.len() != 36 + 3 * count {
        return Err(INVALID);
    }
    Ok(body)
}

pub(super) fn has_ht(mut cap: Reader<'_>) -> Result<bool> {
    let parts = cap.uint(4)?;
    if parts == 0 || cap.0.len() != 2 * parts.count_ones() as usize {
        return Err(Error::Invalid("JPEG 2000 CAP"));
    }
    Ok(parts & 0x20000 != 0)
}

impl MainHeader {
    /// Inspect the SOC/SIZ prefix, including CAP if it immediately follows
    /// SIZ. As in libheif, at least a marker and one further byte must follow
    /// SIZ. No coefficient data or full-image allocation is required.
    ///
    /// This does not validate decodability. Use [super::Codestream::parse]
    /// before submitting a complete packet to a native codec.
    pub fn parse(packet: &[u8]) -> Result<Self> {
        Self::read(Reader(packet)).map_err(|e| if e == Error::Limit { e } else { INVALID })
    }

    fn read(mut input: Reader<'_>) -> Result<Self> {
        let mut size = siz(&mut input)?;
        let capabilities = size.uint(2)? as u16;
        let mut coord = || size.uint(4).map(|v| v as u32);
        let width = coord()?;
        let height = coord()?;
        let x_origin = coord()?;
        let y_origin = coord()?;
        let tile_width = coord()?;
        let tile_height = coord()?;
        let tile_x_origin = coord()?;
        let tile_y_origin = coord()?;
        let count = size.uint(2)?;
        if input.0.len() < 3 {
            return Err(INVALID);
        }
        let high_throughput = input.uint(2)? == 0xff50 && has_ht(segment(&mut input)?)?;
        let mut components = Vec::new();
        components
            .try_reserve_exact(count)
            .map_err(|_| Error::Limit)?;
        for field in size.0.chunks_exact(3) {
            components.push(Component {
                precision: (field[0] & 127) + 1,
                signed: field[0] & 128 != 0,
                h_separation: field[1],
                v_separation: field[2],
            });
        }
        Ok(Self {
            capabilities,
            width,
            height,
            x_origin,
            y_origin,
            tile_width,
            tile_height,
            tile_x_origin,
            tile_y_origin,
            components,
            high_throughput,
        })
    }

    /// Bound the reference grid and estimated OpenJPEG header allocations
    /// before passing a packet to a native codec. Zero caller limits leave
    /// the implementation ceilings in effect. The length includes all tiles.
    pub fn check_tile_budget(
        &self,
        packet_len: usize,
        max_tiles: u64,
        max_tile_header_bytes: u64,
    ) -> Result<()> {
        let h = self;
        if u64::from(h.width) * u64::from(h.height) > 64 << 20 || h.width.max(h.height) > 1 << 20 {
            return Err(Error::Limit);
        }
        if h.tile_width == 0
            || h.tile_height == 0
            || h.tile_x_origin >= h.width
            || h.tile_y_origin >= h.height
        {
            return Err(Error::Invalid("JPEG 2000 tile geometry"));
        }
        let columns = (h.width - h.tile_x_origin).div_ceil(h.tile_width);
        let rows = (h.height - h.tile_y_origin).div_ceil(h.tile_height);
        let tiles = u64::from(columns) * u64::from(rows);
        if max_tiles > 0 && tiles > max_tiles {
            return Err(Error::Limit);
        }
        // Each tile needs at least an SOT segment and an SOD marker.
        if tiles > packet_len as u64 / 14 {
            return Err(Error::Invalid("JPEG 2000 tile count"));
        }
        // Same conservative metadata estimate as libheif 1.23.7's OpenJPEG
        // adapter (8192 bytes per tile, 1088 per component per tile).
        let tile_bytes = 8192 + 1088 * h.components.len() as u64;
        if tiles > 4096 || max_tile_header_bytes > 0 && tiles > max_tile_header_bytes / tile_bytes {
            return Err(Error::Limit);
        }
        Ok(())
    }

    /// As for [super::Codestream::chroma], without requiring equal depths.
    /// Returns None for an unrecognized component sampling arrangement.
    pub fn chroma(&self) -> Option<u8> {
        let sampling = |c: &Component| (c.h_separation, c.v_separation);
        match self.components.as_slice() {
            [y] if sampling(y) == (1, 1) => Some(0),
            [y, cb, cr] if sampling(y) == (1, 1) && sampling(cb) == sampling(cr) => {
                match sampling(cb) {
                    (2, 2) => Some(1),
                    (2, 1) => Some(2),
                    (1, 1) => Some(3),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
