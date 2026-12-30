// SPDX-License-Identifier: LGPL-3.0-or-later
//! Components use one-based IDs. Multiple descriptions can address a
//! single packed channel, and Bayer references have no sample storage.
use super::*;
use crate::{ImageIndex, Orientation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Plane(usize),
    Interleaved,
    Reference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description {
    pub id: u32,
    pub kind: u16,
    pub channel: Channel,
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub format: SampleFormat,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Components {
    pub entries: Vec<Description>,
    /// Component IDs in the row-major order of the Bayer sites, including repeats.
    pub site_ids: Vec<u32>,
}

impl Components {
    pub fn get(&self, id: u32) -> Option<&Description> {
        self.entries
            .get(id.checked_sub(1)? as usize)
            .filter(|c| c.id == id)
    }

    /// Describe decoded YUV planes and an optional separate alpha plane.
    /// Chroma IDs follow HEVC (0 = monochrome, 1 = 420, 2 = 422, 3 = 444).
    pub fn planar(
        width: u32,
        height: u32,
        chroma: u8,
        depth: u8,
        alpha: Option<u8>,
    ) -> Result<Self> {
        let mut layout = match chroma {
            0 => Layout::mono(depth.into()),
            1 => Layout::yuv(depth.into(), Sampling::Yuv420),
            2 => Layout::yuv(depth.into(), Sampling::Yuv422),
            3 => Layout::yuv(depth.into(), Sampling::Full),
            _ => return Err(BAD),
        };
        if let Some(bits) = alpha {
            layout
                .components
                .push(Component::unsigned(kind::ALPHA, bits.into()));
        }
        layout.component_descriptions(width, height)
    }
}

impl Layout {
    /// Describe the logical components before decoding. Channel indices refer
    /// to the independent decoded planes, not the packed on-disk byte layout.
    pub fn component_descriptions(&self, width: u32, height: u32) -> Result<Components> {
        self.check()?;
        if width == 0 || height == 0 {
            return Err(BAD);
        }
        let mut entries = Vec::with_capacity(self.components.len());
        for (i, c) in self.components.iter().enumerate() {
            let (w, h) = self.dimensions(i, width, height)?;
            entries.push(Description {
                id: i as u32 + 1,
                kind: c.kind,
                channel: Channel::Plane(i),
                width: w,
                height: h,
                depth: c.depth,
                format: c.format,
            });
        }
        let mut site_ids = Vec::new();
        if let Some(pattern) = &self.pattern {
            let kinds = pattern.kinds();
            let base = entries.len() as u32 + 1;
            for &kind in &kinds {
                entries.push(Description {
                    id: entries.len() as u32 + 1,
                    kind,
                    channel: Channel::Reference,
                    width: 0,
                    height: 0,
                    depth: 0,
                    format: SampleFormat::Unsigned,
                });
            }
            for site in &pattern.sites {
                site_ids.push(base + kinds.iter().position(|&k| k == site.kind).ok_or(BAD)? as u32);
            }
        }
        Ok(Components { entries, site_ids })
    }
}

/// The single byte buffer backing an 8-bit packed RGB or RGBA raster.
pub struct InterleavedRgb<'a> {
    pub bytes: &'a [u8],
    pub stride: usize,
    pub components: Components,
}

impl<'a> InterleavedRgb<'a> {
    pub fn new(
        bytes: &'a [u8],
        width: u32,
        height: u32,
        stride: usize,
        alpha: bool,
    ) -> Result<Self> {
        let row = (width as usize)
            .checked_mul(if alpha { 4 } else { 3 })
            .ok_or(Error::Limit)?;
        let rows = height.checked_sub(1).ok_or(BAD)?;
        let min = stride
            .checked_mul(rows as usize)
            .and_then(|v| v.checked_add(row))
            .ok_or(Error::Limit)?;
        if stride < row || bytes.len() < min {
            return Err(BAD);
        }
        let mut components = Layout::rgb(8, alpha).component_descriptions(width, height)?;
        for entry in &mut components.entries {
            entry.channel = Channel::Interleaved;
        }
        Ok(Self {
            bytes,
            stride,
            components,
        })
    }
}

fn native_format(item: &PrimaryItem<'_>) -> Result<(u8, u8)> {
    match &item.kind {
        b"hvc1" => {
            let c = item.hevc_config.ok_or(Error::Missing("hvcC"))?;
            crate::HevcEntry::parse(c)?;
            if c[17] & 7 != c[18] & 7 {
                return Err(Error::Unsupported("mixed HEVC bit depths"));
            }
            Ok((c[16] & 3, 8 + (c[17] & 7)))
        }
        b"av01" => {
            let c = item.av1_config.ok_or(Error::Missing("av1C"))?;
            if c.len() < 4 || c[0] != 0x81 {
                return Err(BAD);
            }
            let chroma = match c[2] & 0x1c {
                0x10..=0x1c => 0,
                0x0c => 1,
                0x08 => 2,
                0 => 3,
                _ => return Err(BAD),
            };
            let depth = match c[2] & 0x60 {
                0 => 8,
                0x40 => 10,
                0x60 => 12,
                _ => return Err(BAD),
            };
            Ok((chroma, depth))
        }
        _ => Err(Error::Unsupported("coded component descriptions")),
    }
}

impl ImageIndex<'_> {
    /// Native coded dimensions before applying clean aperture or orientation.
    /// Supports uncompressed items and AV1/HEVC with optional external alpha.
    pub fn component_descriptions(&self, id: u32) -> Result<Components> {
        if id == self.primary_id() && self.item(id).is_some_and(|item| item.kind == *b"grid") {
            return GridReader::from_index(self)?.component_descriptions();
        }
        let item = self.resolve(id)?;
        let alpha = self.alpha_image_id(id)?;
        if item.kind == *b"unci" {
            if alpha.is_some() {
                return AlphaReader::open(self, id)?
                    .layout()?
                    .component_descriptions(item.width, item.height);
            }
            return item
                .coded_view()
                .uncompressed_layout()?
                .component_descriptions(item.width, item.height);
        }
        let (chroma, depth) = native_format(&item)?;
        let alpha_depth = match alpha {
            Some(id) => {
                let aux = self.resolve(id)?;
                if (aux.width, aux.height) != (item.width, item.height) {
                    return Err(Error::Unsupported("different alpha dimensions"));
                }
                Some(native_format(&aux)?.1)
            }
            None => None,
        };
        Components::planar(item.width, item.height, chroma, depth, alpha_depth)
    }
}

/// Checked, little-endian access to dense 32-bit integers and 128-bit
/// complex samples. No pointer alignment or host endianness assumptions.
pub struct ComponentMut<'a> {
    pub description: Description,
    pub stride: usize,
    bytes: &'a mut [u8],
}

impl ComponentMut<'_> {
    fn at<const N: usize>(&mut self, x: u32, y: u32, format: SampleFormat) -> Result<&mut [u8; N]> {
        let d = &self.description;
        if d.format != format || d.depth as usize != 8 * N || x >= d.width || y >= d.height {
            return Err(BAD);
        }
        let start = (y as usize)
            .checked_mul(self.stride)
            .and_then(|v| v.checked_add((x as usize).checked_mul(N)?))
            .ok_or(Error::Limit)?;
        self.bytes
            .get_mut(start..)
            .and_then(|b| b.get_mut(..N))
            .ok_or(BAD)?
            .try_into()
            .map_err(|_| BAD)
    }

    pub fn set_u32(&mut self, x: u32, y: u32, value: u32) -> Result<()> {
        *self.at(x, y, SampleFormat::Unsigned)? = value.to_le_bytes();
        Ok(())
    }
    pub fn get_u32(&mut self, x: u32, y: u32) -> Result<u32> {
        Ok(u32::from_le_bytes(*self.at(
            x,
            y,
            SampleFormat::Unsigned,
        )?))
    }
    pub fn set_complex64(&mut self, x: u32, y: u32, value: (f64, f64)) -> Result<()> {
        let bytes = self.at::<16>(x, y, SampleFormat::Complex)?;
        bytes[..8].copy_from_slice(&value.0.to_le_bytes());
        bytes[8..].copy_from_slice(&value.1.to_le_bytes());
        Ok(())
    }
    pub fn get_complex64(&mut self, x: u32, y: u32) -> Result<(f64, f64)> {
        let bytes = self.at::<16>(x, y, SampleFormat::Complex)?;
        Ok((
            f64::from_le_bytes(bytes[..8].try_into().unwrap()),
            f64::from_le_bytes(bytes[8..].try_into().unwrap()),
        ))
    }
}

impl Image {
    pub fn component_descriptions(&self) -> Result<Components> {
        self.validate_pixels()?;
        self.layout.component_descriptions(self.width, self.height)
    }

    pub fn component_mut(&mut self, id: u32) -> Result<ComponentMut<'_>> {
        let description = *self.component_descriptions()?.get(id).ok_or(BAD)?;
        let Channel::Plane(i) = description.channel else {
            return Err(BAD);
        };
        let stride = description.width as usize * self.layout.components[i].bytes();
        Ok(ComponentMut {
            description,
            stride,
            bytes: &mut self.planes[i],
        })
    }

    /// Crop a full-resolution custom image before applying one orientation.
    /// Preserves each sample verbatim, including complex and signed formats.
    /// Subsampling and Bayer patterns need independent phase adjustments.
    pub fn crop_oriented(
        &self,
        rect: (u32, u32, u32, u32),
        orientation: Orientation,
    ) -> Result<Self> {
        self.validate_pixels()?;
        if self.layout.sampling != Sampling::Full || self.layout.pattern.is_some() {
            return Err(Error::Unsupported("component sampling phase"));
        }
        let (left, top, w, h) = rect;
        if w == 0
            || h == 0
            || w > self.width
            || h > self.height
            || left > self.width - w
            || top > self.height - h
        {
            return Err(BAD);
        }
        use Orientation::*;
        let dims = match orientation {
            Rotate(1 | 3) => (h, w),
            Rotate(0 | 2) | Mirror(0 | 1) => (w, h),
            _ => return Err(BAD),
        };
        let mut layout = self.layout.clone();
        layout.columns = 1;
        layout.rows = 1;
        let mut out = layout.blank(dims.0, dims.1)?;
        out.color = self.color;
        for (i, c) in layout.components.iter().enumerate() {
            let n = c.bytes();
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = match orientation {
                        Rotate(1) => (y, w - 1 - x),
                        Rotate(2) => (w - 1 - x, h - 1 - y),
                        Rotate(3) => (h - 1 - y, x),
                        Mirror(1) => (w - 1 - x, y),
                        Mirror(0) => (x, h - 1 - y),
                        _ => (x, y),
                    };
                    let src = ((top + y) * self.width + left + x) as usize * n;
                    let dst = (dy * dims.0 + dx) as usize * n;
                    out.planes[i][dst..dst + n].copy_from_slice(&self.planes[i][src..src + n]);
                }
            }
        }
        Ok(out)
    }
}
