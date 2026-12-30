// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Boxes, Codestream, Error, PaletteColumn, PaletteTable, Property, Result};
use crate::Nclx;

#[derive(Debug)]
struct Opacity {
    column: usize,
    format: PaletteColumn,
    premultiplied: bool,
}

/// One index per pixel. RGB and optional whole-image opacity each
/// retain their own precision and signedness.
/// Channel association in cdef is applied *after* the cmap lookup.
#[derive(Debug)]
pub struct RgbPalette {
    formats: [PaletteColumn; 3],
    signed_index: bool,
    entries: Vec<u16>,
    columns: [usize; 3],
    opacity: Option<Opacity>,
}

impl RgbPalette {
    /// Largest of the RGB precisions. For native output use [Self::rgb_columns].
    pub fn depth(&self) -> u8 {
        self.formats.iter().map(|f| f.depth).max().unwrap()
    }

    /// RGB formats in reconstructed channel order, independent of PCLR order.
    pub fn rgb_columns(&self) -> [PaletteColumn; 3] {
        self.formats
    }
    pub fn alpha_column(&self) -> Option<PaletteColumn> {
        self.opacity.as_ref().map(|a| a.format)
    }
    pub fn signed_index(&self) -> bool {
        self.signed_index
    }
    pub fn rows(&self) -> usize {
        self.entries.len() / (3 + usize::from(self.opacity.is_some()))
    }

    /// Precision of the opacity samples, if present.
    pub fn alpha_depth(&self) -> Option<u8> {
        self.alpha_column().map(|a| a.depth)
    }

    /// True for cdef type 2. The returned colour samples retain their association.
    pub fn is_premultiplied(&self) -> bool {
        self.opacity.as_ref().is_some_and(|a| a.premultiplied)
    }

    fn row(&self, index: u16) -> Result<&[u16]> {
        let width = 3 + usize::from(self.opacity.is_some());
        let at = usize::from(index) * width;
        self.entries
            .get(at..at + width)
            .ok_or(Error::Invalid("pclr index"))
    }

    /// Return RGB code words at their original precision. Signed values use
    /// the low bits in two's complement. Invalid indices are data errors.
    pub fn rgb(&self, index: u16) -> Result<[u16; 3]> {
        let row = self.row(index)?;
        Ok(self.columns.map(|column| row[column]))
    }

    /// Return the stored samples in RGBA order. For RGB-only tables, alpha
    /// is fully opaque at RGB precision. Otherwise it uses [Self::alpha_depth].
    pub fn rgba(&self, index: u16) -> Result<[u16; 4]> {
        let row = self.row(index)?;
        let [r, g, b] = self.columns.map(|column| row[column]);
        let a = self
            .opacity
            .as_ref()
            .map_or_else(|| u16::MAX >> (16 - self.depth()), |a| row[a.column]);
        Ok([r, g, b, a])
    }
}

impl Codestream {
    /// Check the codestream and its J2K header together. Signed indices
    /// require an explicit palette. Direct images still require unsigned samples.
    pub fn parse_still(
        packet: &[u8],
        header: &[u8],
        color: Option<Nclx>,
    ) -> Result<(Self, Option<RgbPalette>)> {
        let (info, signed) = Self::parse_components(packet)?;
        let mut palette = info.still_palette(header, color)?;
        if signed {
            palette
                .as_mut()
                .ok_or(Error::Unsupported("signed JPEG 2000 direct component"))?
                .signed_index = true;
        }
        Ok((info, palette))
    }

    /// Validate a direct image or an explicitly tagged full-range RGB(A)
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
            // Up to 65535 four-column rows, plus one precision per column.
            let table = PaletteTable::parse(child, 8 * 65535 + 4)?;
            let formats: Vec<_> = table.columns().collect();
            let entries = table.entries;
            if !matches!(formats.len(), 3 | 4) {
                return Err(Error::Unsupported("pclr RGB or RGBA columns"));
            }
            if entries.is_empty()
                || entries.len() / formats.len()
                    > 1usize.checked_shl(self.depth.into()).ok_or(Error::Limit)?
            {
                return Err(Error::Invalid("pclr row count"));
            }
            palette = Some((formats, entries));
        }
        let Some((formats, entries)) = palette else {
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
            match Property::parse(child, 24)? {
                Property::Channels(rows) if channels.is_none() => channels = Some(rows),
                Property::Mapping(rows) if mappings.is_none() => mappings = Some(rows),
                _ => return Err(Error::Invalid("duplicate indexed channel property")),
            }
        }
        let channels = channels.ok_or(Error::Missing("cdef"))?;
        let mappings = mappings.ok_or(Error::Missing("cmap"))?;
        if channels.len() != formats.len() || mappings.len() != formats.len() {
            return Err(Error::Invalid("indexed channel count"));
        }
        let mut columns = [None; 3];
        let mut opacity = None;
        let mut seen = 0;
        for c in channels {
            let i = usize::from(c.index);
            if i >= mappings.len() || seen & (1 << i) != 0 {
                return Err(Error::Invalid("indexed cdef channel"));
            }
            seen |= 1 << i;
            let m = mappings[i];
            if m.kind != 1 || m.component != 0 {
                return Err(Error::Unsupported("palette component mapping"));
            }
            let column = usize::from(m.column);
            let &format = formats
                .get(column)
                .ok_or(Error::Invalid("palette column"))?;
            match (c.kind, c.association) {
                (0, 1..=3) => {
                    if columns[usize::from(c.association - 1)]
                        .replace(column)
                        .is_some()
                    {
                        return Err(Error::Invalid("duplicate palette association"));
                    }
                }
                (1 | 2, 0) if opacity.is_none() => {
                    opacity = Some(Opacity {
                        column,
                        format,
                        premultiplied: c.kind == 2,
                    });
                }
                _ => return Err(Error::Unsupported("indexed cdef mapping")),
            }
        }
        let [Some(r), Some(g), Some(b)] = columns else {
            return Err(Error::Invalid("incomplete indexed RGB"));
        };
        Ok(Some(RgbPalette {
            formats: [formats[r], formats[g], formats[b]],
            signed_index: false,
            entries,
            columns: [r, g, b],
            opacity,
        }))
    }
}
