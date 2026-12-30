// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Boxes, Codestream, Error, Property, Result};
use crate::Nclx;

/// One decoded index per pixel. Columns have a common unsigned precision.
/// Channel association in cdef is applied *after* the cmap lookup.
#[derive(Debug)]
pub struct RgbPalette {
    depth: u8,
    entries: Vec<u16>,
    columns: [usize; 3],
}

impl RgbPalette {
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// Return the RGB sample values at their original precision. An invalid
    /// index is a data error, never an instruction to clamp to the last row.
    pub fn rgb(&self, index: u16) -> Result<[u16; 3]> {
        let at = usize::from(index) * 3;
        let row = self
            .entries
            .get(at..at + 3)
            .ok_or(Error::Invalid("pclr index"))?;
        Ok(self.columns.map(|column| row[column]))
    }
}

impl Codestream {
    /// Validate a direct image or an explicitly tagged full-range RGB
    /// palette. Callers handling only direct codestream planes should keep
    /// using [Self::check_header] so they cannot expose indices as luma.
    pub fn still_palette(&self, header: &[u8], color: Option<Nclx>) -> Result<Option<RgbPalette>> {
        let mut palette = None;
        for child in Boxes::new(header) {
            let child = child?;
            if &child.kind != b"pclr" {
                continue;
            }
            if palette.is_some() {
                return Err(Error::Invalid("duplicate pclr"));
            }
            if self.chroma != 0 || !color.is_some_and(|c| c.matrix == 0 && c.full_range) {
                return Err(Error::Unsupported(
                    "JPEG 2000 palette color or index layout",
                ));
            }
            // Up to 65535 three-column rows, plus one precision per column.
            let Property::Palette { depths, entries } = Property::parse(child, 6 * 65535 + 3)?
            else {
                unreachable!()
            };
            if depths.len() != 3
                || !matches!(depths[0], 8 | 10 | 12 | 16)
                || depths.iter().any(|&d| d != depths[0])
            {
                return Err(Error::Unsupported("pclr RGB precision"));
            }
            if entries.is_empty()
                || entries.len() / 3 > 1usize.checked_shl(self.depth.into()).ok_or(Error::Limit)?
            {
                return Err(Error::Invalid("pclr row count"));
            }
            palette = Some((depths[0], entries));
        }
        let Some((depth, entries)) = palette else {
            self.check_header(header)?;
            return Ok(None);
        };
        let mut channels = None;
        let mut mappings = None;
        for child in Boxes::new(header) {
            let child = child?;
            if &child.kind == b"pclr" {
                continue;
            }
            if !matches!(&child.kind, b"cdef" | b"cmap") {
                return Err(Error::Unsupported("j2kH child"));
            }
            match Property::parse(child, 18)? {
                Property::Channels(rows) if channels.is_none() => channels = Some(rows),
                Property::Mapping(rows) if mappings.is_none() => mappings = Some(rows),
                _ => return Err(Error::Invalid("duplicate JPEG 2000 property")),
            }
        }
        let channels = channels.ok_or(Error::Missing("cdef"))?;
        let mappings = mappings.ok_or(Error::Missing("cmap"))?;
        if channels.len() != 3 || mappings.len() != 3 {
            return Err(Error::Invalid("indexed channel count"));
        }
        let mut columns = [None; 3];
        let mut seen = 0;
        for c in channels {
            if c.kind != 0 || !(1..=3).contains(&c.association) {
                return Err(Error::Unsupported("indexed cdef mapping"));
            }
            if c.index >= 3 || seen & (1 << c.index) != 0 {
                return Err(Error::Invalid("indexed cdef channel"));
            }
            seen |= 1 << c.index;
            let m = mappings[usize::from(c.index)];
            if m.kind != 1 || m.component != 0 {
                return Err(Error::Unsupported("palette component mapping"));
            }
            let dst = &mut columns[usize::from(c.association - 1)];
            if m.column >= 3 || dst.replace(usize::from(m.column)).is_some() {
                return Err(Error::Invalid("palette column or association"));
            }
        }
        let [Some(r), Some(g), Some(b)] = columns else {
            return Err(Error::Invalid("incomplete indexed RGB"));
        };
        Ok(Some(RgbPalette {
            depth,
            entries,
            columns: [r, g, b],
        }))
    }
}
