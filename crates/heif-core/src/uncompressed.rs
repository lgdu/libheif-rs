// SPDX-License-Identifier: LGPL-3.0-or-later
//! ISO/IEC 23001-17 uncompressed images and video. No native codec required.
//! Plane order follows uncC, even when multiple channels have the same type.
//! In multi-Y, repeated luma samples belong to one full-width Y plane.
//! Samples in memory are little-endian, tightly packed in ceil(depth / 8)
//! bytes, with unused high bits zero. Complex samples store real then imaginary.
//! Signed integers retain their two's complement bit pattern at the declared depth.
use crate::{
    ItemError as Error, Nclx, PrimaryItem,
    boxes::{Reader, Result},
    writer::Writer,
};
mod alpha;
pub mod boxes;
pub mod components;
pub use alpha::AlphaReader;
mod region;
pub use region::AlphaRegion;
mod compression;
mod convert;
mod display;
pub use display::RasterTransform;
mod input;
pub use input::RgbInput;
mod grid;
mod parameters;
mod pixels;
pub use grid::{GridOutput, GridReader};
pub use parameters::{UnciEncoder, UnciEncodingOptions, UnciParameters};
mod storage;
pub use compression::{Compression, Units};
mod file;
pub use file::SequenceEncoder;
pub use storage::ChromaEdge;

const MAX_COMPONENTS: usize = 256;
const MAX_BYTES: usize = 256 << 20;
const MAX_URI: usize = 1024;
const BAD: Error = Error::Invalid("uncompressed component layout");

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SampleFormat {
    Unsigned = 0,
    Float = 1,
    Complex = 2,
    Signed = 3,
}
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sampling {
    Full = 0,
    Yuv422 = 1,
    Yuv420 = 2,
    Yuv411 = 3,
}
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interleave {
    Component = 0,
    Pixel = 1,
    Mixed = 2,
    Row = 3,
    TileComponent = 4,
    /// A group contains one Cb, one Cr and two (4:2:2) or four (4:1:1) Y samples.
    MultiY = 5,
}

/// Component identifiers from the component definition box (cmpd).
pub mod kind {
    pub const MONO: u16 = 0;
    pub const Y: u16 = 1;
    pub const CB: u16 = 2;
    pub const CR: u16 = 3;
    pub const RED: u16 = 4;
    pub const GREEN: u16 = 5;
    pub const BLUE: u16 = 6;
    pub const ALPHA: u16 = 7;
    pub const DEPTH: u16 = 8;
    pub const DISPARITY: u16 = 9;
    pub const PALETTE: u16 = 10;
    pub const FILTER_ARRAY: u16 = 11;
    pub const PADDING: u16 = 12;
    pub const CYAN: u16 = 13;
    pub const MAGENTA: u16 = 14;
    pub const YELLOW: u16 = 15;
    pub const BLACK: u16 = 16;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Component {
    /// A cmpd type code. Private types (0x8000 and higher) require a URI.
    pub kind: u16,
    pub uri: Option<String>,
    pub depth: u16,
    pub format: SampleFormat,
    /// Number of bytes per aligned slot. Zero selects bit packing.
    pub align: u8,
}
impl Component {
    pub fn unsigned(kind: u16, depth: u16) -> Self {
        Self {
            kind,
            depth,
            uri: None,
            format: SampleFormat::Unsigned,
            align: 0,
        }
    }
    pub fn bytes(&self) -> usize {
        usize::from(self.depth).div_ceil(8)
    }
    pub fn is_chroma(&self) -> bool {
        matches!(self.kind, kind::CB | kind::CR)
    }
    fn check(&self) -> Result<()> {
        if let Some(uri) = &self.uri {
            if self.kind < 0x8000 || uri.is_empty() || uri.len() > MAX_URI || uri.contains('\0') {
                return Err(BAD);
            }
        } else if self.kind >= 0x8000 {
            return Err(BAD);
        }
        if self.depth == 0 || (self.align != 0 && usize::from(self.align) < self.bytes()) {
            return Err(BAD);
        }
        match self.format {
            SampleFormat::Float if !matches!(self.depth, 16 | 32 | 64 | 128) => {
                return Err(Error::Unsupported("floating-point component"));
            }
            SampleFormat::Complex if !matches!(self.depth, 32 | 64 | 128) => {
                return Err(Error::Unsupported("complex component"));
            }
            _ if self.depth > 128 => return Err(Error::Unsupported("component precision")),
            _ => {}
        }
        Ok(())
    }
}

/// One filter site. Gain is preserved as IEEE 754 binary32 bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Site {
    pub kind: u16,
    pub gain_bits: u32,
}

/// Repeating filter array in row-major order. The sites refer to colour
/// descriptions, not independent image planes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BayerPattern {
    pub width: u16,
    pub height: u16,
    pub sites: Vec<Site>,
}
impl BayerPattern {
    fn kinds(&self) -> Vec<u16> {
        let mut kinds = Vec::new();
        for s in &self.sites {
            if !kinds.contains(&s.kind) {
                kinds.push(s.kind)
            }
        }
        kinds
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Layout {
    pub pattern: Option<BayerPattern>,
    pub components: Vec<Component>,
    pub sampling: Sampling,
    pub interleave: Interleave,
    /// Physical order within one multi-Y group, indexed into the dense
    /// planes in `components`. Empty for all other interleave modes.
    pub multi_y_order: Vec<u16>,
    pub little_endian: bool,
    pub pixel_size: u32,
    pub row_align: u32,
    pub tile_align: u32,
    pub columns: u32,
    pub rows: u32,
    /// Number of bytes in a block of whole samples. Zero disables blocks.
    pub block_size: u8,
    pub block_pad_lsb: bool,
    pub block_little_endian: bool,
    pub block_reversed: bool,
    pub pad_unknown: bool,
}
impl Layout {
    pub fn new(components: Vec<Component>, interleave: Interleave) -> Self {
        Self {
            pattern: None,
            components,
            interleave,
            multi_y_order: Vec::new(),
            sampling: Sampling::Full,
            little_endian: false,
            pixel_size: 0,
            row_align: 0,
            tile_align: 0,
            columns: 1,
            rows: 1,
            block_size: 0,
            block_pad_lsb: false,
            block_little_endian: false,
            block_reversed: false,
            pad_unknown: false,
        }
    }
    /// Build a packed YUV layout from the order on the wire, for example
    /// `[kind::CB, kind::Y, kind::CR, kind::Y]` for UYVY.
    pub fn multi_y(depth: u16, sampling: Sampling, order: &[u16]) -> Result<Self> {
        if order.len() > 6 {
            return Err(BAD);
        }
        let fields = order
            .iter()
            .map(|&k| Component::unsigned(k, depth))
            .collect();
        let (components, order) = Self::collect_luma(fields)?;
        let mut layout = Self::new(components, Interleave::MultiY);
        layout.multi_y_order = order;
        layout.sampling = sampling;
        layout.check_description()?;
        Ok(layout)
    }

    fn collect_luma(fields: Vec<Component>) -> Result<(Vec<Component>, Vec<u16>)> {
        let mut components: Vec<Component> = Vec::new();
        let mut order = Vec::with_capacity(fields.len());
        for field in fields {
            let i = if let Some(i) = components.iter().position(|c| c.kind == field.kind) {
                if field.kind != kind::Y || field != components[i] {
                    return Err(BAD);
                }
                i
            } else {
                components.push(field);
                components.len() - 1
            };
            order.push(i as u16);
        }
        Ok((components, order))
    }

    /// Iterate over validated descriptors in storage order. Multi-Y maps
    /// multiple sample positions to the same plane and cmpd entry.
    fn field_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let n = if self.interleave == Interleave::MultiY {
            self.multi_y_order.len()
        } else {
            self.components.len()
        };
        (0..n).map(|i| self.multi_y_order.get(i).map_or(i, |&v| usize::from(v)))
    }

    pub fn rgb(depth: u16, alpha: bool) -> Self {
        let end = if alpha { kind::ALPHA } else { kind::BLUE };
        Self::new(
            (kind::RED..=end)
                .map(|k| Component::unsigned(k, depth))
                .collect(),
            Interleave::Pixel,
        )
    }
    pub fn yuv(depth: u16, sampling: Sampling) -> Self {
        let mut layout = Self::new(
            (kind::Y..=kind::CR)
                .map(|k| Component::unsigned(k, depth))
                .collect(),
            Interleave::Component,
        );
        layout.sampling = sampling;
        layout
    }
    pub fn mono(depth: u16) -> Self {
        Self::new(
            vec![Component::unsigned(kind::MONO, depth)],
            Interleave::Component,
        )
    }
    pub fn is_monochrome(&self) -> bool {
        self.components.len() == 1 && self.components[0].kind == kind::MONO
    }
    fn short(profile: [u8; 4]) -> Result<Self> {
        use Interleave::*;
        use Sampling::*;
        let (types, mode, sampling): (&[u16], _, _) = match &profile {
            b"2vuy" => return Self::multi_y(8, Yuv422, &[2, 1, 3, 1]),
            b"yuv2" => return Self::multi_y(8, Yuv422, &[1, 2, 1, 3]),
            b"yvyu" => return Self::multi_y(8, Yuv422, &[1, 3, 1, 2]),
            b"vyuy" => return Self::multi_y(8, Yuv422, &[3, 1, 2, 1]),
            b"yuv1" => return Self::multi_y(8, Yuv411, &[1, 1, 2, 1, 1, 3]),
            b"y210" | b"v210" | b"v410" => {
                let mut layout = match &profile {
                    b"y210" => Self::multi_y(10, Yuv422, &[1, 2, 1, 3])?,
                    b"v210" => Self::multi_y(10, Yuv422, &[2, 1, 3, 1])?,
                    _ => Self::new(
                        [2, 1, 3].map(|k| self::Component::unsigned(k, 10)).to_vec(),
                        Pixel,
                    ),
                };
                layout.block_size = if &profile == b"y210" { 2 } else { 4 };
                layout.block_little_endian = true;
                layout.block_reversed = &profile != b"y210";
                layout.block_pad_lsb = &profile != b"v210";
                return Ok(layout);
            }
            b"rgb3" => (&[4, 5, 6], Pixel, Full),
            b"rgba" => (&[4, 5, 6, 7], Pixel, Full),
            b"abgr" => (&[7, 6, 5, 4], Pixel, Full),
            b"v308" => (&[3, 1, 2], Pixel, Full),
            b"v408" => (&[2, 1, 3, 7], Pixel, Full),
            b"i420" => (&[1, 2, 3], Component, Yuv420),
            b"yv20" => (&[1, 3, 2], Component, Yuv420),
            b"yu22" => (&[1, 2, 3], Component, Yuv422),
            b"yv22" => (&[1, 3, 2], Component, Yuv422),
            b"nv12" => (&[1, 2, 3], Mixed, Yuv420),
            b"nv21" => (&[1, 3, 2], Mixed, Yuv420),
            _ => return Err(Error::Unsupported("uncC short profile")),
        };
        let mut layout = Self::new(
            types
                .iter()
                .map(|&k| self::Component::unsigned(k, 8))
                .collect(),
            mode,
        );
        layout.sampling = sampling;
        Ok(layout)
    }
    /// Parse property payloads, excluding their outer size and fourcc.
    pub fn parse(cmpd: Option<&[u8]>, unc_c: &[u8]) -> Result<Self> {
        Self::parse_properties(cmpd, unc_c, None)
    }
    pub fn parse_properties(
        cmpd: Option<&[u8]>,
        unc_c: &[u8],
        cpat: Option<&[u8]>,
    ) -> Result<Self> {
        let layout = Self::describe(cmpd, unc_c, cpat)?;
        layout.check_storage_extent()?;
        Ok(layout)
    }
    // Resolving component indices and metadata does not require a buffer
    // large enough for the declared pixels. Keep this intermediate layout
    // private until its storage requirements have also been checked.
    fn describe(cmpd: Option<&[u8]>, unc_c: &[u8], cpat: Option<&[u8]>) -> Result<Self> {
        let mut r = Reader(unc_c);
        let (version, _) = r.full(1, 0)?;
        let profile = r.fourcc()?;
        if version == 1 {
            r.end()?;
            if cpat.is_some() {
                return Err(BAD);
            }
            return Self::short(profile);
        }
        let definitions = boxes::definitions(cmpd.ok_or(Error::Missing("cmpd"))?)?;
        let config = boxes::Configuration::read(&mut r, profile)?;
        r.end()?;
        let mut components = Vec::with_capacity(config.components.len());
        for channel in config.components {
            let def = definitions.get(usize::from(channel.index)).ok_or(BAD)?;
            components.push(Component {
                kind: def.kind,
                uri: def.uri.clone(),
                depth: channel.depth,
                format: channel.format,
                align: channel.align,
            });
        }
        let pattern = if let Some(bytes) = cpat {
            let mut grid = Reader(bytes);
            grid.full(0, 0)?;
            let width = grid.uint(2)?;
            let height = grid.uint(2)?;
            let n = width * height;
            if n > 4096 {
                return Err(Error::Limit);
            }
            let mut sites = Vec::with_capacity(n);
            for _ in 0..n {
                let def = definitions.get(grid.uint(4)?).ok_or(BAD)?;
                sites.push(Site {
                    kind: def.kind,
                    gain_bits: grid.uint(4)? as u32,
                })
            }
            grid.end()?;
            Some(BayerPattern {
                width: width as u16,
                height: height as u16,
                sites,
            })
        } else {
            None
        };
        let (components, multi_y_order) = if config.interleave == Interleave::MultiY {
            Self::collect_luma(components)?
        } else {
            (components, Vec::new())
        };
        let layout = Self {
            pattern,
            components,
            multi_y_order,
            sampling: config.sampling,
            interleave: config.interleave,
            block_size: config.block_size,
            little_endian: config.little_endian,
            block_pad_lsb: config.block_pad_lsb,
            block_little_endian: config.block_little_endian,
            block_reversed: config.block_reversed,
            pad_unknown: config.pad_unknown,
            pixel_size: config.pixel_size,
            row_align: config.row_align,
            tile_align: config.tile_align,
            columns: config.columns,
            rows: config.rows,
        };
        layout.check_description()?;
        Ok(layout)
    }

    pub(crate) fn check(&self) -> Result<usize> {
        let size = self.check_description()?;
        self.check_storage_extent()?;
        Ok(size)
    }

    fn check_storage_extent(&self) -> Result<()> {
        // A component-interleaved tile contains at least one aligned row
        // per component. Reject impossible 64-bit sample sizes separately
        // from the local resource limit, without enumerating the grid.
        if self.interleave == Interleave::Component {
            let rows = u128::from(self.row_align.max(1)) * self.components.len() as u128;
            let align = u128::from(self.tile_align.max(1));
            let minimum = rows.div_ceil(align) * align;
            if minimum > u128::from(u64::MAX) / u128::from(self.columns) / u128::from(self.rows) {
                return Err(BAD);
            }
        }
        if u64::from(self.columns) * u64::from(self.rows) > 65536 {
            return Err(Error::Limit);
        }
        Ok(())
    }
    fn check_description(&self) -> Result<usize> {
        if self.components.is_empty() || self.columns == 0 || self.rows == 0 {
            return Err(BAD);
        }
        if self.components.len() > MAX_COMPONENTS || self.pixel_size > 256 {
            return Err(Error::Limit);
        }
        let mut size = 56;
        let filters = self
            .components
            .iter()
            .filter(|c| c.kind == kind::FILTER_ARRAY)
            .count();
        if let Some(pattern) = &self.pattern {
            if filters != 1
                || pattern.sites.is_empty()
                || pattern.sites.len() > 4096
                || usize::from(pattern.width) * usize::from(pattern.height) != pattern.sites.len()
                || pattern
                    .sites
                    .iter()
                    // heif-gen-bayer's RGBW pattern uses luma for the white
                    // reference sites. RGB-only demosaicing is checked separately.
                    .any(|s| !matches!(s.kind, kind::Y | kind::RED | kind::GREEN | kind::BLUE))
            {
                return Err(BAD);
            }
            let n = pattern.kinds().len();
            if n + self.components.len() > MAX_COMPONENTS {
                return Err(Error::Limit);
            }
            size += 16 + pattern.sites.len() * 8 + n * 2;
        } else if filters != 0 {
            return Err(Error::Missing("cpat"));
        }
        let mut chroma = Vec::new();
        for (i, c) in self.components.iter().enumerate() {
            c.check()?;
            if c.is_chroma() {
                chroma.push(i)
            }
            size += 7 + c.uri.as_ref().map_or(0, |s| s.len() + 1);
            if self.little_endian && c.depth > 8 && c.align == 0 && c.depth % 8 != 0 {
                return Err(Error::Unsupported("unaligned little-endian sample"));
            }
        }
        if self.sampling != Sampling::Full || self.interleave == Interleave::Mixed {
            if chroma.len() != 2
                || self.components[chroma[0]].kind == self.components[chroma[1]].kind
                || !self.components.iter().any(|c| c.kind == kind::Y)
            {
                return Err(BAD);
            }
            if self.interleave == Interleave::Mixed && chroma[1] != chroma[0] + 1 {
                return Err(BAD);
            }
            if matches!(self.interleave, Interleave::Pixel | Interleave::Row) {
                return Err(Error::Unsupported("subsampled interleave"));
            }
        }
        if self.interleave == Interleave::MultiY {
            let lumas = match self.sampling {
                Sampling::Yuv422 => 2,
                Sampling::Yuv411 => 4,
                _ => return Err(BAD),
            };
            if self.components.len() != 3 || self.multi_y_order.len() != lumas + 2 {
                return Err(BAD);
            }
            let mut counts = [0; 3];
            let mut seen = 0;
            for i in self.field_indices() {
                let c = self.components.get(i).ok_or(BAD)?;
                if counts[i] == 0 {
                    if seen != i {
                        return Err(BAD);
                    }
                    seen += 1;
                }
                counts[i] += 1;
                if c.kind != kind::Y && counts[i] != 1 {
                    return Err(BAD);
                }
            }
            if seen != 3 {
                return Err(BAD);
            }
            size += (lumas - 1) * 5;
        } else if !self.multi_y_order.is_empty() {
            return Err(BAD);
        }
        if self.pixel_size != 0 && self.interleave != Interleave::Pixel {
            return Err(BAD);
        }
        if self.block_size == 0
            && (self.block_pad_lsb || self.block_little_endian || self.block_reversed)
        {
            return Err(BAD);
        }
        if self.block_size != 0
            && (self.block_size > 16
                || self.little_endian
                || self.components.iter().any(|c| c.align != 0))
        {
            return Err(Error::Unsupported("uncompressed block layout"));
        }
        Ok(size)
    }
    pub(crate) fn write_properties(&self, w: &mut Writer) {
        let colors = self
            .pattern
            .as_ref()
            .map_or_else(Vec::new, BayerPattern::kinds);
        let d = w.start(b"cmpd");
        w.u32((self.components.len() + colors.len()) as u32);
        for c in &self.components {
            boxes::write_definition(w, c.kind, c.uri.as_deref());
        }
        for &color in &colors {
            w.u16(color)
        }
        w.end(d);
        let u = w.start(b"uncC");
        w.u32(0);
        boxes::Configuration::ordered(self, [0; 4]).write(w);
        w.end(u);
        if let Some(pattern) = &self.pattern {
            let pos = w.start(b"cpat");
            w.u32(0);
            w.u16(pattern.width);
            w.u16(pattern.height);
            for s in &pattern.sites {
                let index = colors.iter().position(|&k| k == s.kind).unwrap();
                w.u32((self.components.len() + index) as u32);
                w.u32(s.gain_bits);
            }
            w.end(pos);
        }
    }
}

/// Each plane is an independent dense sample array in descriptor order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub color: Option<Nclx>,
    pub layout: Layout,
    pub planes: Vec<Vec<u8>>,
}
