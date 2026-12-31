// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO/IEC 23001-17 property boxes, independent of a particular image item.
//! Reading metadata does not allocate pixels or imply that the storage format
//! is decodable. [Layout::parse](super::Layout::parse) additionally resolves
//! component indices and enforces the pixel decoder's resource limits.
use super::{
    BAD, Error, Interleave, Layout, MAX_BYTES, MAX_COMPONENTS, MAX_URI, Reader, Result,
    SampleFormat, Sampling, Writer,
};
use crate::boxes::Boxes;
use std::fmt;
mod dump;

const MAX_UNITS: usize = 65_536;
const TOO_MANY_TILES: Error = Error::Unsupported("uncC tile count");
const CHROMA_RANGE: Error = Error::Invalid("cloc chroma location");

/// One compressed entity at an absolute byte offset within its item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressedUnit {
    pub offset: u64,
    pub size: u64,
}

const OFFSETS: [usize; 5] = [0, 2, 3, 4, 8];
const SIZES: [usize; 5] = [1, 2, 3, 4, 8];

fn unit_widths(code: usize) -> Result<(usize, usize)> {
    if code & 3 != 0 {
        return Err(BAD);
    }
    Ok((
        *OFFSETS.get(code >> 5).ok_or(BAD)?,
        *SIZES.get((code >> 2) & 7).ok_or(BAD)?,
    ))
}

// Independent of usize, so even a 32-bit reader can inspect 64-bit offsets.
fn wide(r: &mut Reader<'_>, n: usize) -> Result<u64> {
    let mut bytes = [0; 8];
    bytes[8 - n..].copy_from_slice(r.take(n)?);
    Ok(u64::from_be_bytes(bytes))
}

impl CompressedUnit {
    fn end(self) -> Result<u64> {
        if self.size >= u64::MAX - self.offset {
            return Err(Error::Invalid("icef unit range"));
        }
        Ok(self.offset + self.size)
    }
}

pub(super) fn read_units(r: &mut Reader<'_>) -> Result<Vec<CompressedUnit>> {
    let (offset_width, size_width) = unit_widths(r.uint(1)?)?;
    let count = r.uint(4)?;
    if count > MAX_UNITS {
        return Err(Error::Limit);
    }
    if count > r.0.len() / (offset_width + size_width) {
        return Err(Error::Truncated);
    }
    let mut units = Vec::with_capacity(count);
    let mut next = 0;
    for _ in 0..count {
        let offset = if offset_width == 0 {
            next
        } else {
            wide(r, offset_width)?
        };
        let unit = CompressedUnit {
            offset,
            size: wide(r, size_width)?,
        };
        next = unit.end()?;
        units.push(unit);
    }
    Ok(units)
}

fn write_units(w: &mut Writer, units: &[CompressedUnit]) -> Result<()> {
    if units.len() > MAX_UNITS {
        return Err(Error::Limit);
    }
    let (mut offset_code, mut size_code) = (0, 0);
    let mut next = 0;
    let mut contiguous = true;
    for &unit in units {
        if unit.size == 0 {
            return Err(Error::Invalid("empty compressed unit"));
        }
        contiguous &= next == unit.offset;
        next = unit.end()?;
        let bytes = |n: u64| (64 - n.leading_zeros() as usize).div_ceil(8);
        offset_code = offset_code.max(OFFSETS.partition_point(|&n| n < bytes(unit.offset)));
        size_code = size_code.max(SIZES.partition_point(|&n| n < bytes(unit.size)));
    }
    if contiguous {
        offset_code = 0;
    }
    // Non-contiguous units can all have explicit zero offsets.
    else {
        offset_code = offset_code.max(1);
    }
    w.0.push(((offset_code << 5) | (size_code << 2)) as u8);
    w.u32(units.len() as u32);
    for unit in units {
        w.0.extend_from_slice(&unit.offset.to_be_bytes()[8 - OFFSETS[offset_code]..]);
        w.0.extend_from_slice(&unit.size.to_be_bytes()[8 - SIZES[size_code]..]);
    }
    Ok(())
}

/// One `cmpd` entry. User-defined types (0x8000 and up) carry a URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub kind: u16,
    pub uri: Option<String>,
}

impl fmt::Display for Definition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMES: [&str; 17] = [
            "monochrome",
            "Y",
            "Cb",
            "Cr",
            "red",
            "green",
            "blue",
            "alpha",
            "depth",
            "disparity",
            "palette",
            "filter-array",
            "padded",
            "cyan",
            "magenta",
            "yellow",
            "key (black)",
        ];
        if let Some(name) = NAMES.get(usize::from(self.kind)) {
            f.write_str(name)
        } else {
            write!(f, "{:#x}", self.kind)
        }
    }
}

pub(super) fn definitions(payload: &[u8]) -> Result<Vec<Definition>> {
    let mut r = Reader(payload);
    let count = r.uint(4)?;
    if !(1..=MAX_COMPONENTS).contains(&count) {
        return Err(Error::Limit);
    }
    let mut defs = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = r.uint(2)? as u16;
        let uri = if kind >= 0x8000 {
            let n =
                r.0.iter()
                    .take(MAX_URI + 1)
                    .position(|&c| c == 0)
                    .ok_or(BAD)?;
            let s = std::str::from_utf8(r.take(n)?).map_err(|_| BAD)?;
            r.take(1)?;
            Some(s.to_owned())
        } else {
            None
        };
        defs.push(Definition { kind, uri });
    }
    r.end()?;
    Ok(defs)
}

pub(super) fn write_definition(w: &mut Writer, kind: u16, uri: Option<&str>) {
    w.u16(kind);
    if let Some(uri) = uri {
        w.0.extend_from_slice(uri.as_bytes());
        w.0.push(0);
    }
}

/// One `uncC` entry before resolving its index against `cmpd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub index: u16,
    pub depth: u16,
    pub format: SampleFormat,
    pub align: u8,
}

impl Channel {
    fn validate(self) -> Result<()> {
        if !(1..=256).contains(&self.depth)
            || (self.align != 0 && u16::from(self.align) * 8 < self.depth)
        {
            return Err(BAD);
        }
        Ok(())
    }
}

/// Long-form `uncC`, including its original profile and component indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub profile: [u8; 4],
    pub components: Vec<Channel>,
    pub sampling: Sampling,
    pub interleave: Interleave,
    pub block_size: u8,
    pub little_endian: bool,
    pub block_pad_lsb: bool,
    pub block_little_endian: bool,
    pub block_reversed: bool,
    pub pad_unknown: bool,
    pub pixel_size: u32,
    pub row_align: u32,
    pub tile_align: u32,
    pub columns: u32,
    pub rows: u32,
}

impl Configuration {
    pub(super) fn read(r: &mut Reader<'_>, profile: [u8; 4]) -> Result<Self> {
        let n = r.uint(4)?;
        if !(1..=MAX_COMPONENTS).contains(&n) {
            return Err(Error::Limit);
        }
        let mut components = Vec::with_capacity(n);
        for _ in 0..n {
            let channel = Channel {
                index: r.uint(2)? as u16,
                depth: r.uint(1)? as u16 + 1,
                format: match r.uint(1)? {
                    0 => SampleFormat::Unsigned,
                    1 => SampleFormat::Float,
                    2 => SampleFormat::Complex,
                    3 => SampleFormat::Signed,
                    _ => return Err(BAD),
                },
                align: r.uint(1)? as u8,
            };
            channel.validate()?;
            components.push(channel);
        }
        let sampling = match r.uint(1)? {
            0 => Sampling::Full,
            1 => Sampling::Yuv422,
            2 => Sampling::Yuv420,
            3 => Sampling::Yuv411,
            _ => return Err(BAD),
        };
        let interleave = match r.uint(1)? {
            0 => Interleave::Component,
            1 => Interleave::Pixel,
            2 => Interleave::Mixed,
            3 => Interleave::Row,
            4 => Interleave::TileComponent,
            5 => Interleave::MultiY,
            _ => return Err(BAD),
        };
        let block_size = r.uint(1)? as u8;
        let f = r.uint(1)?;
        if f & 7 != 0 {
            return Err(BAD);
        }
        let mut word = || r.uint(4).map(|v| v as u32);
        Ok(Self {
            profile,
            components,
            sampling,
            interleave,
            block_size,
            little_endian: f & 128 != 0,
            block_pad_lsb: f & 64 != 0,
            block_little_endian: f & 32 != 0,
            block_reversed: f & 16 != 0,
            pad_unknown: f & 8 != 0,
            pixel_size: word()?,
            row_align: word()?,
            tile_align: word()?,
            columns: word()?.checked_add(1).ok_or(TOO_MANY_TILES)?,
            rows: word()?.checked_add(1).ok_or(TOO_MANY_TILES)?,
        })
    }

    /// Build an explicit configuration with definitions in plane order.
    pub fn from_layout(layout: &Layout, profile: [u8; 4]) -> Result<Self> {
        layout.check()?;
        Ok(Self::ordered(layout, profile))
    }

    pub(super) fn ordered(l: &Layout, profile: [u8; 4]) -> Self {
        Self {
            profile,
            components: l
                .field_indices()
                .map(|i| {
                    let c = &l.components[i];
                    Channel {
                        index: i as u16,
                        depth: c.depth,
                        align: c.align,
                        format: c.format,
                    }
                })
                .collect(),
            sampling: l.sampling,
            interleave: l.interleave,
            block_size: l.block_size,
            little_endian: l.little_endian,
            block_pad_lsb: l.block_pad_lsb,
            block_little_endian: l.block_little_endian,
            block_reversed: l.block_reversed,
            pad_unknown: l.pad_unknown,
            pixel_size: l.pixel_size,
            row_align: l.row_align,
            tile_align: l.tile_align,
            columns: l.columns,
            rows: l.rows,
        }
    }

    pub(super) fn write(&self, w: &mut Writer) {
        w.0.extend_from_slice(&self.profile);
        w.u32(self.components.len() as u32);
        for c in &self.components {
            w.u16(c.index);
            w.0.extend_from_slice(&[(c.depth - 1) as u8, c.format as u8, c.align]);
        }
        let flags = (self.little_endian as u8) << 7
            | (self.block_pad_lsb as u8) << 6
            | (self.block_little_endian as u8) << 5
            | (self.block_reversed as u8) << 4
            | (self.pad_unknown as u8) << 3;
        w.0.extend_from_slice(&[
            self.sampling as u8,
            self.interleave as u8,
            self.block_size,
            flags,
        ]);
        for n in [
            self.pixel_size,
            self.row_align,
            self.tile_align,
            self.columns - 1,
            self.rows - 1,
        ] {
            w.u32(n);
        }
    }
}

/// Errors specific to an isolated property, before the item-level checks.
/// Version and parameter errors retain libheif's distinction between an
/// unsupported feature and a malformed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxError {
    UnsupportedVersion { kind: [u8; 4], version: u8 },
    UnsupportedParameter(&'static str),
    InvalidParameter(&'static str),
    Item(Error),
}

impl From<Error> for BoxError {
    fn from(value: Error) -> Self {
        match value {
            TOO_MANY_TILES => Self::UnsupportedParameter("uncC tile count"),
            CHROMA_RANGE => Self::InvalidParameter("cloc chroma location"),
            e => Self::Item(e),
        }
    }
}

impl fmt::Display for BoxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion { kind, version } => write!(
                f,
                "{} box data version {version} is not implemented yet",
                String::from_utf8_lossy(kind)
            ),
            Self::UnsupportedParameter(field) => write!(f, "unsupported {field}"),
            Self::InvalidParameter(field) => write!(f, "invalid {field}"),
            Self::Item(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for BoxError {}

/// Sensor parameters use IEEE 754 binary32 bits, preserving the `0xffffffff`
/// "no filter" sentinel and any NaN payloads across read/write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    Definitions(Vec<Definition>),
    Configuration(Configuration),
    ShortProfile([u8; 4]),
    Compression {
        codec: [u8; 4],
        unit_type: u8,
    },
    Units(Vec<CompressedUnit>),
    ChromaLocation(u8),
    Polarization {
        ids: Vec<u32>,
        width: u16,
        height: u16,
        angles: Vec<u32>,
    },
    BadPixels {
        ids: Vec<u32>,
        applied: bool,
        rows: Vec<u32>,
        columns: Vec<u32>,
        pixels: Vec<[u32; 2]>,
    },
    NonUniformity {
        ids: Vec<u32>,
        applied: bool,
        width: u32,
        height: u32,
        gains: Vec<u32>,
        offsets: Vec<u32>,
    },
}

impl Property {
    pub fn kind(&self) -> [u8; 4] {
        *match self {
            Self::Definitions(_) => b"cmpd",
            Self::Configuration(_) | Self::ShortProfile(_) => b"uncC",
            Self::Compression { .. } => b"cmpC",
            Self::Units(_) => b"icef",
            Self::ChromaLocation(_) => b"cloc",
            Self::Polarization { .. } => b"splz",
            Self::BadPixels { .. } => b"sbpm",
            Self::NonUniformity { .. } => b"snuc",
        }
    }
    /// `cmpd` is an ordinary box without a FullBox version byte.
    pub fn version(&self) -> Option<u8> {
        match self {
            Self::Definitions(_) => None,
            Self::ShortProfile(_) => Some(1),
            _ => Some(0),
        }
    }
}

fn count(width: u32, height: u32, limit: usize) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(Error::Invalid("sensor dimensions"));
    }
    let n = u64::from(width) * u64::from(height);
    if n > limit as u64 {
        return Err(Error::Limit);
    }
    Ok(n as usize)
}

fn words(r: &mut Reader<'_>, n: usize) -> Result<Vec<u32>> {
    let bytes = r.take(n.checked_mul(4).ok_or(Error::Limit)?)?;
    let mut values = Vec::new();
    values.try_reserve_exact(n).map_err(|_| Error::Limit)?;
    values.extend(
        bytes
            .chunks_exact(4)
            .map(|b| u32::from_be_bytes(b.try_into().unwrap())),
    );
    Ok(values)
}

fn read_ids(r: &mut Reader<'_>) -> Result<Vec<u32>> {
    let n = r.uint(4)?;
    if n > MAX_COMPONENTS {
        return Err(Error::Limit);
    }
    words(r, n)
}

fn write_ids(w: &mut Writer, ids: &[u32]) -> Result<()> {
    if ids.len() > MAX_COMPONENTS {
        return Err(Error::Limit);
    }
    w.u32(ids.len() as u32);
    for &id in ids {
        w.u32(id);
    }
    Ok(())
}

/// A single property plus its original size and header length for diagnostics.
/// Constructed boxes, like libheif's in-memory boxes, have no source header.
#[derive(Clone, Debug)]
pub struct UncompressedBox {
    pub data: Property,
    size: usize,
    header_size: usize,
}

impl UncompressedBox {
    pub fn new(data: Property) -> Self {
        Self {
            data,
            size: 0,
            header_size: 0,
        }
    }

    pub fn parse(bytes: &[u8]) -> std::result::Result<Self, BoxError> {
        Self::parse_with_tile_limit(bytes, 65_536)
    }

    /// Inspect a larger tile grid without allocating any tiles. The image
    /// decoder always enforces its own limit, independently of this argument.
    pub fn parse_with_tile_limit(
        bytes: &[u8],
        max_tiles: u64,
    ) -> std::result::Result<Self, BoxError> {
        let mut boxes = Boxes::new(bytes);
        let view = boxes.next().ok_or(Error::Truncated)??;
        if boxes.next().is_some() {
            return Err(Error::Invalid("multiple property boxes").into());
        }
        Self::read(view, bytes.len(), max_tiles)
    }

    /// Parse an item property without copying a potentially large correction table.
    pub fn from_property(view: crate::BoxView<'_>) -> std::result::Result<Property, BoxError> {
        let size = view.payload.len().saturating_add(8);
        Ok(Self::read(
            crate::BoxView {
                payload_offset: 8,
                ..view
            },
            size,
            u64::MAX,
        )?
        .data)
    }

    fn read(
        view: crate::BoxView<'_>,
        size: usize,
        max_tiles: u64,
    ) -> std::result::Result<Self, BoxError> {
        use Property::*;
        if size > MAX_BYTES {
            return Err(Error::Limit.into());
        }
        let kind = view.kind;
        let full = kind != *b"cmpd";
        let mut r = Reader(view.payload);
        let version = if full {
            let version = r.uint(1)? as u8;
            if version > u8::from(kind == *b"uncC") {
                return Err(BoxError::UnsupportedVersion { kind, version });
            }
            if r.uint(3)? != 0 {
                return Err(Error::Unsupported("property flags").into());
            }
            version
        } else {
            0
        };
        let data = match &kind {
            b"cmpd" => Definitions(definitions(r.take(r.0.len())?)?),
            b"uncC" => {
                let profile = r.fourcc()?;
                if version == 1 {
                    Layout::short(profile)?;
                    ShortProfile(profile)
                } else {
                    let c = self::Configuration::read(&mut r, profile)?;
                    if u64::from(c.columns) * u64::from(c.rows) > max_tiles || c.pixel_size > 256 {
                        return Err(Error::Limit.into());
                    }
                    Configuration(c)
                }
            }
            b"cmpC" => {
                let codec = r.fourcc()?;
                let unit_type = r.uint(1)? as u8;
                if unit_type > 4 {
                    return Err(Error::Invalid("cmpC unit type").into());
                }
                Compression { codec, unit_type }
            }
            b"icef" => Units(read_units(&mut r)?),
            b"cloc" => {
                let location = r.uint(1)? as u8;
                if location > 6 {
                    return Err(CHROMA_RANGE.into());
                }
                ChromaLocation(location)
            }
            b"splz" => {
                let ids = read_ids(&mut r)?;
                let width = r.uint(2)? as u16;
                let height = r.uint(2)? as u16;
                let n = count(width.into(), height.into(), 4096)?;
                Polarization {
                    ids,
                    width,
                    height,
                    angles: words(&mut r, n)?,
                }
            }
            b"sbpm" => {
                let ids = read_ids(&mut r)?;
                let applied = r.uint(1)? & 0x80 != 0;
                let (nr, nc, np) = (r.uint(4)?, r.uint(4)?, r.uint(4)?);
                // Check all three lengths together before reserving any storage.
                if nr as u64 + nc as u64 + 2 * np as u64 > (r.0.len() / 4) as u64 {
                    return Err(Error::Truncated.into());
                }
                let rows = words(&mut r, nr)?;
                let columns = words(&mut r, nc)?;
                let mut pixels = Vec::new();
                pixels.try_reserve_exact(np).map_err(|_| Error::Limit)?;
                for _ in 0..np {
                    pixels.push([r.uint(4)? as u32, r.uint(4)? as u32]);
                }
                BadPixels {
                    ids,
                    applied,
                    rows,
                    columns,
                    pixels,
                }
            }
            b"snuc" => {
                let ids = read_ids(&mut r)?;
                let flags = r.uint(1)?;
                if flags & 0x7f != 0 {
                    return Err(Error::Invalid("snuc reserved flags").into());
                }
                let width = r.uint(4)? as u32;
                let height = r.uint(4)? as u32;
                let n = count(width, height, MAX_BYTES / 8)?;
                if r.0.len() < n * 8 {
                    return Err(Error::Truncated.into());
                }
                NonUniformity {
                    ids,
                    applied: flags != 0,
                    width,
                    height,
                    gains: words(&mut r, n)?,
                    offsets: words(&mut r, n)?,
                }
            }
            _ => return Err(Error::Unsupported("uncompressed property").into()),
        };
        r.end()?;
        Ok(Self {
            data,
            size,
            header_size: view.payload_offset + usize::from(full) * 4,
        })
    }

    /// Write a complete box. `icef` uses the shortest widths covering all
    /// entries and implicit offsets if the compressed units are contiguous.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.data.encode()
    }
}
impl Property {
    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        use Property::*;
        let mut w = Writer(Vec::new());
        let start = w.start(&self.kind());
        if let Some(version) = self.version() {
            w.u32(u32::from(version) << 24);
        }
        match self {
            Definitions(defs) => {
                if !(1..=MAX_COMPONENTS).contains(&defs.len()) {
                    return Err(Error::Limit);
                }
                w.u32(defs.len() as u32);
                for def in defs {
                    if (def.kind >= 0x8000) != def.uri.is_some()
                        || def
                            .uri
                            .as_ref()
                            .is_some_and(|s| s.len() > MAX_URI || s.contains('\0'))
                    {
                        return Err(BAD);
                    }
                    write_definition(&mut w, def.kind, def.uri.as_deref());
                }
            }
            Configuration(c) => {
                if !(1..=MAX_COMPONENTS).contains(&c.components.len()) || c.pixel_size > 256 {
                    return Err(Error::Limit);
                }
                if c.rows == 0 || c.columns == 0 {
                    return Err(BAD);
                }
                for channel in &c.components {
                    channel.validate()?;
                }
                c.write(&mut w);
            }
            ShortProfile(p) => {
                Layout::short(*p)?;
                w.0.extend_from_slice(p);
            }
            Compression { codec, unit_type } => {
                if *unit_type > 4 {
                    return Err(Error::Invalid("cmpC unit type"));
                }
                w.0.extend_from_slice(codec);
                w.0.push(*unit_type);
            }
            Units(units) => write_units(&mut w, units)?,
            ChromaLocation(v) => {
                if *v > 6 {
                    return Err(CHROMA_RANGE);
                }
                w.0.push(*v);
            }
            Polarization {
                ids,
                width,
                height,
                angles,
            } => {
                write_ids(&mut w, ids)?;
                if angles.len() != count((*width).into(), (*height).into(), 4096)? {
                    return Err(Error::Invalid("splz pattern"));
                }
                w.u16(*width);
                w.u16(*height);
                for &bits in angles {
                    w.u32(bits);
                }
            }
            BadPixels {
                ids,
                applied,
                rows,
                columns,
                pixels,
            } => {
                write_ids(&mut w, ids)?;
                w.0.push(u8::from(*applied) << 7);
                let n = rows.len() as u64 + columns.len() as u64 + 2 * pixels.len() as u64;
                if n > ((MAX_BYTES - w.0.len() - 12) / 4) as u64 {
                    return Err(Error::Limit);
                }
                w.0.try_reserve_exact(n as usize * 4 + 12)
                    .map_err(|_| Error::Limit)?;
                for count in [rows.len(), columns.len(), pixels.len()] {
                    w.u32(count as u32);
                }
                for &value in rows.iter().chain(columns).chain(pixels.iter().flatten()) {
                    w.u32(value);
                }
            }
            NonUniformity {
                ids,
                applied,
                width,
                height,
                gains,
                offsets,
            } => {
                write_ids(&mut w, ids)?;
                w.0.push(u8::from(*applied) << 7);
                w.u32(*width);
                w.u32(*height);
                let n = count(*width, *height, (MAX_BYTES - w.0.len()) / 8)?;
                if gains.len() != n || offsets.len() != n {
                    return Err(Error::Invalid("snuc arrays"));
                }
                w.0.try_reserve_exact(n * 8).map_err(|_| Error::Limit)?;
                for &bits in gains.iter().chain(offsets) {
                    w.u32(bits);
                }
            }
        }
        w.end(start);
        Ok(w.0)
    }
}
