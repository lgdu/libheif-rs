// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Boxes, Codestream, Error, Property, Result};
use crate::Nclx;

#[derive(Debug)]
struct Opacity {
    column: usize,
    depth: u8,
    premultiplied: bool,
}

/// One index per pixel. RGB shares an unsigned precision. An optional
/// whole-image opacity channel may use a different unsigned precision.
/// Channel association in cdef is applied *after* the cmap lookup.
#[derive(Debug)]
pub struct RgbPalette {
    depth: u8,
    entries: Vec<u16>,
    columns: [usize; 3],
    opacity: Option<Opacity>,
}

impl RgbPalette {
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// Precision of the opacity samples, if present.
    pub fn alpha_depth(&self) -> Option<u8> {
        self.opacity.as_ref().map(|a| a.depth)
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

    /// Return RGB at its original precision. Invalid indices are data errors.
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
            .map_or_else(|| u16::MAX >> (16 - self.depth), |a| row[a.column]);
        Ok([r, g, b, a])
    }
}

impl Codestream {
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
            let Property::Palette { depths, entries } = Property::parse(child, 8 * 65535 + 4)?
            else {
                unreachable!()
            };
            if !matches!(depths.len(), 3 | 4) {
                return Err(Error::Unsupported("pclr RGB or RGBA columns"));
            }
            if entries.is_empty()
                || entries.len() / depths.len()
                    > 1usize.checked_shl(self.depth.into()).ok_or(Error::Limit)?
            {
                return Err(Error::Invalid("pclr row count"));
            }
            palette = Some((depths, entries));
        }
        let Some((depths, entries)) = palette else {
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
        if channels.len() != depths.len() || mappings.len() != depths.len() {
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
            let &depth = depths.get(column).ok_or(Error::Invalid("palette column"))?;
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
                        depth,
                        premultiplied: c.kind == 2,
                    });
                }
                _ => return Err(Error::Unsupported("indexed cdef mapping")),
            }
        }
        let [Some(r), Some(g), Some(b)] = columns else {
            return Err(Error::Invalid("incomplete indexed RGB"));
        };
        let depth = depths[r];
        if !matches!(depth, 8 | 10 | 12 | 16) || depths[g] != depth || depths[b] != depth {
            return Err(Error::Unsupported("pclr RGB precision"));
        }
        Ok(Some(RgbPalette {
            depth,
            entries,
            columns: [r, g, b],
            opacity,
        }))
    }
}
