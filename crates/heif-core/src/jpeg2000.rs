// SPDX-License-Identifier: LGPL-3.0-or-later
//! JPEG 2000 image and sequence configuration. The same j2k1/j2ki
//! container signalling is used with both Part 1 and HT block coding.
use crate::{
    Boxes, ItemError as Error,
    boxes::{Reader, Result},
    writer::Writer,
};

mod main_header;
pub use main_header::{Component, MainHeader};
mod table;
pub use table::{PaletteColumn, PaletteTable};
mod palette;
pub use palette::RgbPalette;
mod properties;
pub(crate) use properties::validate_palettes;
pub use properties::{Channel, Layer, Mapping, Property};

/// Build a j2kH payload for direct, unsigned grey or Y/Cb/Cr components.
pub fn header(monochrome: bool) -> Vec<u8> {
    let mut cdef = Vec::new();
    let count: u16 = if monochrome { 1 } else { 3 };
    cdef.extend(count.to_be_bytes());
    for index in 0..count {
        cdef.extend(index.to_be_bytes());
        cdef.extend([0, 0]);
        cdef.extend((index + 1).to_be_bytes());
    }
    let mut out = Writer(Vec::new());
    out.leaf(b"cdef", &cdef);
    out.0
}

/// Resolve the supported direct component mapping. Never treat a palette
/// index, opacity channel or a channel permutation as a luma sample.
pub fn components(header: &[u8]) -> Result<u8> {
    let mut channels = None;
    let mut mapping = None;
    for child in Boxes::new(header) {
        let child = child?;
        if !matches!(&child.kind, b"cdef" | b"cmap") {
            return Err(Error::Unsupported("j2kH child"));
        }
        // The direct path supports up to three 6-byte channel records.
        match Property::parse(child, 18)? {
            Property::Channels(rows) if channels.is_none() => {
                let n = rows.len();
                if !matches!(n, 1 | 3) {
                    return Err(Error::Unsupported("JPEG 2000 channels"));
                }
                let mut seen = 0;
                for c in rows {
                    if usize::from(c.index) >= n || seen & (1 << c.index) != 0 {
                        return Err(Error::Invalid("cdef channel"));
                    }
                    if c.kind != 0 || c.association != c.index + 1 {
                        return Err(Error::Unsupported("cdef mapping"));
                    }
                    seen |= 1 << c.index;
                }
                channels = Some(n as u8);
            }
            Property::Mapping(rows) if mapping.is_none() => {
                if rows
                    .iter()
                    .enumerate()
                    .any(|(i, m)| usize::from(m.component) != i || m.kind != 0 || m.column != 0)
                {
                    return Err(Error::Unsupported("cmap mapping"));
                }
                mapping = Some(rows.len() as u8);
            }
            _ => return Err(Error::Invalid("duplicate JPEG 2000 property")),
        }
    }
    let count = channels.ok_or(Error::Missing("cdef"))?;
    if mapping.is_some_and(|n| n != count) {
        return Err(Error::Invalid("cmap channels"));
    }
    Ok(count)
}

/// Verified fields from the main codestream header. The native codec
/// remains responsible for decoding tile parts and entropy-coded data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Codestream {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub depth: u8,
    /// 0 grey, 1 4:2:0, 2 4:2:2, 3 4:4:4.
    pub chroma: u8,
    pub high_throughput: bool,
    pub reversible: bool,
    pub levels: u8,
    pub progression: u8,
    pub block_size: (u16, u16),
}

fn segment<'a>(r: &mut Reader<'a>) -> Result<Reader<'a>> {
    let len = r
        .uint(2)?
        .checked_sub(2)
        .ok_or(Error::Invalid("JPEG 2000 marker length"))?;
    Ok(Reader(r.take(len)?))
}

impl Codestream {
    pub fn parse(packet: &[u8]) -> Result<Self> {
        let (info, signed) = Self::parse_components(packet)?;
        if signed {
            return Err(Error::Unsupported("signed JPEG 2000 direct component"));
        }
        Ok(info)
    }

    fn parse_components(packet: &[u8]) -> Result<(Self, bool)> {
        if packet.len() > 256 << 20 {
            return Err(Error::Limit);
        }
        let mut r = Reader(packet);
        if !packet.ends_with(&[0xff, 0xd9]) {
            return Err(Error::Invalid("JPEG 2000 SOC/SIZ/EOC"));
        }
        let mut siz = main_header::siz(&mut r)?;
        let high_throughput = siz.uint(2)? & 0x4000 != 0;
        let width = siz.uint(4)? as u32;
        let height = siz.uint(4)? as u32;
        if siz.uint(8)? != 0 {
            return Err(Error::Unsupported("JPEG 2000 image origin"));
        }
        let tile_width = siz.uint(4)? as u32;
        let tile_height = siz.uint(4)? as u32;
        if siz.uint(8)? != 0 {
            return Err(Error::Unsupported("JPEG 2000 tile origin"));
        }
        if [width, height, tile_width, tile_height].contains(&0) {
            return Err(Error::Invalid("JPEG 2000 dimensions"));
        }
        if u64::from(width) * u64::from(height) > 64 << 20
            || [width, height, tile_width, tile_height]
                .into_iter()
                .any(|v| v > 1 << 20)
            || u64::from(width.div_ceil(tile_width)) * u64::from(height.div_ceil(tile_height))
                > 4096
        {
            return Err(Error::Limit);
        }
        let count = siz.uint(2)?;
        if !matches!(count, 1 | 3) {
            return Err(Error::Unsupported("JPEG 2000 components"));
        }
        let field = siz.uint(1)? as u8;
        let signed = field & 128 != 0;
        if signed && count != 1 {
            return Err(Error::Unsupported("signed JPEG 2000 colour"));
        }
        let precision = field & 127;
        if !matches!(precision, 7 | 9 | 11 | 15) || siz.uint(2)? != 0x101 {
            return Err(Error::Unsupported(
                "JPEG 2000 signedness, precision or sampling",
            ));
        }
        let chroma = if count == 1 {
            0
        } else {
            let c = siz.take(3)?;
            if c[0] != precision || siz.take(3)? != c {
                return Err(Error::Unsupported("JPEG 2000 mixed components"));
            }
            match (c[1], c[2]) {
                (2, 2) => 1,
                (2, 1) => 2,
                (1, 1) => 3,
                _ => return Err(Error::Unsupported("JPEG 2000 subsampling")),
            }
        };
        siz.end()?;
        let mut cod = None;
        let mut cap = None;
        for _ in 0..1024 {
            let marker = r.uint(2)?;
            if marker == 0xff90 {
                if segment(&mut r)?.0.len() != 8 {
                    return Err(Error::Invalid("JPEG 2000 SOT"));
                }
                if cap.unwrap_or(false) != high_throughput {
                    return Err(Error::Invalid("JPEG 2000 HT capability"));
                }
                let (reversible, levels, progression, block_size) =
                    cod.ok_or(Error::Missing("JPEG 2000 COD"))?;
                return Ok((
                    Self {
                        width,
                        height,
                        tile_width,
                        tile_height,
                        depth: precision + 1,
                        chroma,
                        high_throughput,
                        reversible,
                        levels,
                        progression,
                        block_size,
                    },
                    signed,
                ));
            }
            let mut s = segment(&mut r)?;
            match marker {
                0xff50 if cap.is_none() => {
                    cap = Some(main_header::has_ht(s)?);
                }
                0xff52 if cod.is_none() => {
                    let flags = s.uint(1)?;
                    let order = s.uint(1)?;
                    if order > 4 || s.uint(2)? == 0 || s.uint(1)? != 0 {
                        return Err(Error::Unsupported(
                            "JPEG 2000 progression, layers or transform",
                        ));
                    }
                    let levels = s.uint(1)?;
                    let x = s.uint(1)?;
                    let y = s.uint(1)?;
                    let style = s.uint(1)?;
                    let transform = s.uint(1)?;
                    if levels > 32
                        || x + y > 8
                        || transform > 1
                        || (style & 64 != 0) != high_throughput
                        || style & 128 != 0
                        || s.0.len() != if flags & 1 == 1 { levels + 1 } else { 0 }
                    {
                        return Err(Error::Invalid("JPEG 2000 coding style"));
                    }
                    cod = Some((transform == 1, levels as u8, order as u8, (4 << x, 4 << y)));
                }
                // TLM, PLM, QCD, QCC, RGN, POC, PPM, CRG and COM.
                0xff55 | 0xff57 | 0xff5c..=0xff60 | 0xff63 | 0xff64 => {}
                0xff50..=0xff52 => {
                    return Err(Error::Invalid("duplicate JPEG 2000 marker"));
                }
                _ => return Err(Error::Unsupported("JPEG 2000 marker")),
            }
        }
        Err(Error::Limit)
    }

    pub fn check_header(&self, header: &[u8]) -> Result<()> {
        if components(header)? != if self.chroma == 0 { 1 } else { 3 } {
            return Err(Error::Invalid("JPEG 2000 cdef/SIZ mismatch"));
        }
        Ok(())
    }
}
