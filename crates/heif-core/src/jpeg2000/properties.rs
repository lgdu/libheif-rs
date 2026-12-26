// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{Error, Reader, Result, Writer};
use crate::BoxView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub index: u16,
    pub kind: u16,
    pub association: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub component: u16,
    pub kind: u8,
    pub column: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layer {
    pub id: u16,
    pub discard_levels: u8,
    pub decode_layers: u16,
}

/// Individual configuration boxes. Parsing a palette does not imply
/// support for rendering indexed color through a codec adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    Channels(Vec<Channel>),
    Mapping(Vec<Mapping>),
    Layers(Vec<Layer>),
    /// Unsigned 1..=16 bit columns. Entries are packed row by row.
    Palette {
        depths: Vec<u8>,
        entries: Vec<u16>,
    },
}

fn allocate<T>(count: usize, limit: usize) -> Result<Vec<T>> {
    if count > limit / size_of::<T>() {
        return Err(Error::Limit);
    }
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    Ok(values)
}

impl Property {
    /// `limit` bounds the combined byte size of the decoded arrays.
    pub fn parse(child: BoxView<'_>, limit: usize) -> Result<Self> {
        Self::read(child, limit, false)
    }

    /// Parse with the compatibility budget for the libheif C++ palette
    /// layout. That representation accounts for one vector per row, even
    /// though Rust stores all rows densely. The compact Rust limit still
    /// applies. Other property types are handled as in [Self::parse].
    pub fn parse_with_libheif_budget(child: BoxView<'_>, limit: usize) -> Result<Self> {
        Self::read(child, limit, true)
    }

    fn read(child: BoxView<'_>, limit: usize, charge_rows: bool) -> Result<Self> {
        let mut r = Reader(child.payload);
        let result = match &child.kind {
            b"cdef" => {
                let n = r.uint(2)?;
                if r.0.len() != 6 * n {
                    return Err(Error::Invalid("cdef length"));
                }
                let mut rows = allocate(n, limit)?;
                for _ in 0..n {
                    rows.push(Channel {
                        index: r.uint(2)? as u16,
                        kind: r.uint(2)? as u16,
                        association: r.uint(2)? as u16,
                    });
                }
                Self::Channels(rows)
            }
            b"cmap" => {
                let n = r.0.len() / 4;
                if n == 0 || n > u16::MAX as usize || r.0.len() != 4 * n {
                    return Err(Error::Invalid("cmap length"));
                }
                let mut rows = allocate(n, limit)?;
                for _ in 0..n {
                    rows.push(Mapping {
                        component: r.uint(2)? as u16,
                        kind: r.uint(1)? as u8,
                        column: r.uint(1)? as u8,
                    });
                }
                Self::Mapping(rows)
            }
            b"j2kL" => {
                r.full(0, 0)?;
                let n = r.uint(2)?;
                if r.0.len() != 5 * n {
                    return Err(Error::Invalid("j2kL length"));
                }
                let mut rows = allocate(n, limit)?;
                for _ in 0..n {
                    rows.push(Layer {
                        id: r.uint(2)? as u16,
                        discard_levels: r.uint(1)? as u8,
                        decode_layers: r.uint(2)? as u16,
                    });
                }
                Self::Layers(rows)
            }
            b"pclr" => {
                let (n, raw) = palette_header(&mut r)?;
                let cols = raw.len();
                if raw.iter().any(|&p| p > 15) {
                    return Err(Error::Unsupported("signed or wide pclr column"));
                }
                let stride = cols + raw.iter().filter(|&&p| p >= 8).count();
                if n * stride != r.0.len() {
                    return Err(Error::Invalid("pclr entries"));
                }
                if charge_rows && n > limit / (size_of::<Vec<u16>>() + cols * size_of::<u16>()) {
                    return Err(Error::Limit);
                }
                let mut depths = allocate(cols, limit)?;
                depths.extend(raw.iter().map(|p| p + 1));
                let mut entries = allocate(n * cols, limit - cols)?;
                for _ in 0..n {
                    for &bits in &depths {
                        let v = r.uint(if bits > 8 { 2 } else { 1 })?;
                        if v >= 1 << bits {
                            return Err(Error::Invalid("pclr value"));
                        }
                        entries.push(v as u16);
                    }
                }
                Self::Palette { depths, entries }
            }
            _ => return Err(Error::Unsupported("JPEG 2000 property")),
        };
        r.end()?;
        Ok(result)
    }

    /// Serialize one complete box, including its size and FourCC. A default
    /// empty palette is omitted, as in libheif.
    pub fn to_box(&self) -> Result<Vec<u8>> {
        let mut out = Writer(Vec::new());
        let n16 = |n| u16::try_from(n).map_err(|_| Error::Limit);
        let pos = match self {
            Self::Channels(channels) => {
                let pos = out.start(b"cdef");
                out.u16(n16(channels.len())?);
                for c in channels {
                    out.u16(c.index);
                    out.u16(c.kind);
                    out.u16(c.association);
                }
                pos
            }
            Self::Mapping(mappings) => {
                if mappings.is_empty() {
                    return Err(Error::Invalid("cmap length"));
                }
                n16(mappings.len())?;
                let pos = out.start(b"cmap");
                for m in mappings {
                    out.u16(m.component);
                    out.0.extend([m.kind, m.column]);
                }
                pos
            }
            Self::Layers(layers) => {
                let pos = out.start(b"j2kL");
                out.u32(0);
                out.u16(n16(layers.len())?);
                for l in layers {
                    out.u16(l.id);
                    out.0.push(l.discard_levels);
                    out.u16(l.decode_layers);
                }
                pos
            }
            Self::Palette { depths, entries } => {
                if depths.is_empty() && entries.is_empty() {
                    return Ok(Vec::new());
                }
                if depths.is_empty()
                    || depths.len() > 255
                    || depths.iter().any(|d| !(1..=16).contains(d))
                    || entries.len() % depths.len() != 0
                {
                    return Err(Error::Invalid("pclr columns"));
                }
                let pos = out.start(b"pclr");
                out.u16(n16(entries.len() / depths.len())?);
                out.0.push(depths.len() as u8);
                out.0.extend(depths.iter().map(|p| p - 1));
                for (&v, &bits) in entries.iter().zip(depths.iter().cycle()) {
                    if u32::from(v) >= 1 << bits {
                        return Err(Error::Invalid("pclr value"));
                    }
                    if bits > 8 {
                        out.u16(v);
                    } else {
                        out.0.push(v as u8);
                    }
                }
                pos
            }
        };
        out.end(pos);
        Ok(out.0)
    }
}

// Keep this check independent of rendering support. A palette with zero
// columns is invalid even when its j2kH is not selected for display.
pub(crate) fn validate_palettes(data: &[u8]) -> Result<()> {
    fn walk(data: &[u8], depth: u8, remaining: &mut usize) -> Result<()> {
        if depth > 16 {
            return Err(Error::Limit);
        }
        for child in crate::Boxes::new(data) {
            let child = child?;
            *remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
            match &child.kind {
                b"pclr" => {
                    palette_header(&mut Reader(child.payload))?;
                }
                b"j2kH" => walk(child.payload, depth + 1, remaining)?,
                _ => {}
            }
        }
        Ok(())
    }
    let mut remaining = 65536;
    walk(data, 1, &mut remaining)
}

fn palette_header<'a>(r: &mut Reader<'a>) -> Result<(usize, &'a [u8])> {
    let n = r.uint(2)?;
    let cols = r.uint(1)?;
    if cols == 0 {
        return Err(Error::Invalid("pclr columns"));
    }
    let raw = r.take(cols)?;
    let stride: usize = raw
        .iter()
        .map(|&p| (usize::from(p & 127) + 1).div_ceil(8))
        .sum();
    if n * stride > r.0.len() {
        return Err(Error::Truncated);
    }
    Ok((n, raw))
}

/// Print a newly constructed box in libheif's diagnostic format. The
/// parsed payload has no retained source offsets or serialized header.
impl std::fmt::Display for Property {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Channels(_) => "cdef",
            Self::Mapping(_) => "cmap",
            Self::Layers(_) => "j2kL",
            Self::Palette { .. } => "pclr",
        };
        writeln!(f, "Box: {name} -----\nsize: 0   (header size: 0)")?;
        match self {
            Self::Channels(channels) => {
                for c in channels {
                    writeln!(
                        f,
                        "channel_index: {}, channel_type: {}, channel_association: {}",
                        c.index, c.kind, c.association
                    )?;
                }
            }
            Self::Mapping(mappings) => {
                for m in mappings {
                    writeln!(
                        f,
                        "component_index: {}, mapping_type: {}, palette_colour: {}",
                        m.component, m.kind, m.column
                    )?;
                }
            }
            Self::Layers(layers) => {
                for l in layers {
                    writeln!(
                        f,
                        "layer_id: {}, discard_levels: {}, decode_layers: {}",
                        l.id, l.discard_levels, l.decode_layers
                    )?;
                }
            }
            Self::Palette { depths, entries } => {
                let count = entries.len().checked_div(depths.len()).unwrap_or(0);
                write!(f, "NE: {count}, NPC: {}, B: ", depths.len())?;
                for d in depths {
                    write!(f, "{d}, ")?;
                }
                writeln!(f)?;
            }
        }
        Ok(())
    }
}
