// SPDX-License-Identifier: LGPL-3.0-or-later
//! JP2 palette column precision and signedness. Packed integers use the
//! low declared bits, exactly like heif_core::uncompressed::Image.
use super::{
    Error, Reader, Result, Writer,
    properties::{allocate, palette_header},
};
use crate::BoxView;

/// A palette column, independent of the precision of its source index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteColumn {
    pub depth: u8,
    pub signed: bool,
}

impl PaletteColumn {
    fn decode(byte: u8) -> Self {
        Self {
            depth: (byte & 127) + 1,
            signed: byte & 128 != 0,
        }
    }
    fn encode(self) -> Result<u8> {
        if !(1..=16).contains(&self.depth) {
            return Err(Error::Unsupported("pclr column precision"));
        }
        Ok((self.depth - 1) | if self.signed { 128 } else { 0 })
    }

    /// Numeric value of a low-bit-aligned code. Signed columns use two's complement.
    pub fn value(self, code: u16) -> Result<i32> {
        self.encode()?;
        let range = 1i32 << self.depth;
        let code = i32::from(code);
        if code >= range {
            return Err(Error::Invalid("pclr value"));
        }
        Ok(if self.signed && code >= range / 2 {
            code - range
        } else {
            code
        })
    }
}

/// A dense, row-major PCLR table with independently typed columns.
/// [super::Property::Palette] retains its unsigned-only representation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteTable {
    pub(super) formats: Vec<u8>,
    pub(super) entries: Vec<u16>,
}

impl PaletteTable {
    /// Construct from raw, low-bit-aligned column codes.
    pub fn new(columns: &[PaletteColumn], entries: Vec<u16>) -> Result<Self> {
        if !(1..=255).contains(&columns.len())
            || entries.len() % columns.len() != 0
            || entries.len() / columns.len() > u16::MAX as usize
        {
            return Err(Error::Invalid("pclr dimensions"));
        }
        let formats = columns.iter().map(|c| c.encode()).collect::<Result<_>>()?;
        for (&c, &value) in columns.iter().cycle().zip(&entries) {
            c.value(value)?;
        }
        Ok(Self { formats, entries })
    }

    pub fn columns(&self) -> impl ExactSizeIterator<Item = PaletteColumn> + '_ {
        self.formats.iter().map(|&f| PaletteColumn::decode(f))
    }

    pub fn entries(&self) -> &[u16] {
        &self.entries
    }

    /// Bound the precision bytes and the uncompressed u16 array together.
    pub fn parse(child: BoxView<'_>, limit: usize) -> Result<Self> {
        if &child.kind != b"pclr" {
            return Err(Error::Invalid("expected pclr"));
        }
        Self::read(&mut Reader(child.payload), limit, false, true)
    }

    pub(super) fn read(
        r: &mut Reader<'_>,
        limit: usize,
        charge_rows: bool,
        signed: bool,
    ) -> Result<Self> {
        let (n, raw) = palette_header(r)?;
        let cols = raw.len();
        if raw.iter().any(|&p| p & 127 > 15 || (!signed && p > 15)) {
            return Err(Error::Unsupported("signed or wide pclr column"));
        }
        let stride = cols + raw.iter().filter(|&&p| p & 127 >= 8).count();
        if n * stride != r.0.len() {
            return Err(Error::Invalid("pclr entries"));
        }
        if charge_rows && n > limit / (size_of::<Vec<u16>>() + cols * size_of::<u16>()) {
            return Err(Error::Limit);
        }
        let mut formats = allocate(cols, limit)?;
        formats.extend_from_slice(raw);
        let mut entries = allocate(n * cols, limit - cols)?;
        for _ in 0..n {
            for &byte in raw {
                let column = PaletteColumn::decode(byte);
                let size = usize::from(column.depth).div_ceil(8);
                let value = r.uint(size)?;
                let mask = (1usize << column.depth) - 1;
                // Accept zero padding and complete sign extension. Other
                // nonzero high bits would change the numeric value.
                if value > mask
                    && !(column.signed
                        && value & (1 << (column.depth - 1)) != 0
                        && value | mask == (1 << (8 * size)) - 1)
                {
                    return Err(Error::Invalid("pclr value"));
                }
                entries.push((value & mask) as u16);
            }
        }
        Ok(Self { formats, entries })
    }

    /// Write the whole box using zero padding above the column precision.
    pub fn to_box(&self) -> Vec<u8> {
        let mut out = Writer(Vec::new());
        let pos = out.start(b"pclr");
        out.u16((self.entries.len() / self.formats.len()) as u16);
        out.0.push(self.formats.len() as u8);
        out.0.extend_from_slice(&self.formats);
        for (&f, &v) in self.formats.iter().cycle().zip(&self.entries) {
            if f & 127 >= 8 {
                out.u16(v);
            } else {
                out.0.push(v as u8);
            }
        }
        out.end(pos);
        out.0
    }
}
