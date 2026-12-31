// SPDX-License-Identifier: LGPL-3.0-or-later
//! HEIF region annotations. Geometry is expressed in the reference coordinate
//! space of the rgan item. The mask reference list is positional.
use super::{Error, ImageIndex, MAX_DERIVED_PIXELS, MAX_ITEM_BYTES, Reader, Result, item_data};

mod transform;
mod write;
pub use transform::RegionTransform;
pub use write::RegionWriter;

type Point = (i32, i32);
type Size = (u32, u32);
const MAX_POINTS: usize = 1 << 20;

/// A region's origin can lie outside its associated image. Mask placement
/// is independent of the sample dimensions of the referenced image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Region {
    Point(Point),
    Rectangle {
        origin: Point,
        size: Size,
    },
    Ellipse {
        center: Point,
        radii: Size,
    },
    Polygon(Vec<Point>),
    Polyline(Vec<Point>),
    /// One bit per sample, MSB first, without row padding.
    InlineMask {
        origin: Point,
        size: Size,
        data: Vec<u8>,
    },
    /// A zero width or height on write inherits that axis from `ispe` on read.
    ReferencedMask {
        origin: Point,
        size: Size,
        item_id: u32,
    },
}

/// One `rgan` item. Use [ImageIndex::region_item_ids] to find its ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionItem {
    pub reference_size: Size,
    pub regions: Vec<Region>,
}

/// Tightly packed single-channel mask. Multi-byte samples are little endian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskImage {
    pub width: u32,
    pub height: u32,
    pub bits: u8,
    pub bytes: Vec<u8>,
}

fn pixels((w, h): Size) -> Result<usize> {
    let n = u64::from(w) * u64::from(h);
    if n == 0 {
        return Err(Error::Invalid("zero mask size"));
    }
    if n > MAX_DERIVED_PIXELS {
        return Err(Error::Limit);
    }
    Ok(n as usize)
}

impl MaskImage {
    /// Write an 8-bit monochrome mask as the visible primary item of a mif1 file.
    pub fn encode_primary(&self) -> Result<Vec<u8>> {
        self.validate()?;
        if self.bits != 8 {
            return Err(Error::Unsupported("mski encoding depth"));
        }
        let mut w = crate::writer::Writer(Vec::new());
        w.0.try_reserve_exact(self.bytes.len() + 512)
            .map_err(|_| Error::Limit)?;
        crate::FileType::new(*b"mif1", 0, &[*b"mif1", *b"miaf"])
            .map_err(|_| Error::Invalid("mask brand"))?
            .write_to(&mut w.0)
            .map_err(|_| Error::Limit)?;
        let (meta, iprp, ipco, offset) =
            crate::single::start_item(&mut w, b"mski", self.bytes.len());
        w.leaf(b"mskC", &[0, 0, 0, 0, self.bits]);
        let ispe = w.start(b"ispe");
        w.u32(0);
        w.u32(self.width);
        w.u32(self.height);
        w.end(ispe);
        w.leaf(b"pixi", &[0, 0, 0, 0, 1, self.bits]);
        w.end(ipco);
        let ipma = w.start(b"ipma");
        w.u32(0);
        w.u32(1);
        w.u16(1);
        w.0.extend_from_slice(&[3, 0x81, 2, 3]);
        w.end(ipma);
        w.end(iprp);
        w.end(meta);
        w.patch(offset, w.0.len() + 8);
        w.leaf(b"mdat", &self.bytes);
        Ok(w.0)
    }

    fn validate(&self) -> Result<()> {
        if !matches!(self.bits, 8 | 16) {
            return Err(Error::Unsupported("mski depth"));
        }
        let n = pixels((self.width, self.height))? * usize::from(self.bits / 8);
        if n > MAX_ITEM_BYTES {
            return Err(Error::Limit);
        }
        if self.bytes.len() != n {
            return Err(Error::Invalid("mask length"));
        }
        Ok(())
    }
}

impl Region {
    /// Pack the high bits of an 8-bit plane. As in libheif, crop or
    /// zero-pad on the right and bottom to match the declared region.
    pub fn inline_mask(origin: Point, size: Size, source: &MaskImage) -> Result<Self> {
        source.validate()?;
        if source.bits != 8 {
            return Err(Error::Unsupported("inline mask source depth"));
        }
        let mut data = vec![0; pixels(size)?.div_ceil(8)];
        for y in 0..size.1.min(source.height) as usize {
            for x in 0..size.0.min(source.width) as usize {
                let i = y * size.0 as usize + x;
                data[i / 8] |= (source.bytes[y * source.width as usize + x] & 128) >> (i % 8);
            }
        }
        Ok(Self::InlineMask { origin, size, data })
    }

    /// Expand binary mask bits to 0 or 255. The last byte alone may be padded.
    pub fn expand_inline_mask(&self) -> Result<MaskImage> {
        let Self::InlineMask { size, data, .. } = self else {
            return Err(Error::Invalid("not an inline mask"));
        };
        let n = pixels(*size)?;
        if data.len() != n.div_ceil(8) {
            return Err(Error::Invalid("inline mask length"));
        }
        Ok(MaskImage {
            width: size.0,
            height: size.1,
            bits: 8,
            bytes: (0..n)
                .map(|i| {
                    if data[i / 8] & (128 >> (i % 8)) != 0 {
                        255
                    } else {
                        0
                    }
                })
                .collect(),
        })
    }
}

impl ImageIndex<'_> {
    /// Associated region items in reference order. This does not load their extents.
    pub fn region_item_ids(&self, image_id: u32) -> impl Iterator<Item = u32> + '_ {
        self.references()
            .filter(move |e| {
                &e.kind == b"cdsc"
                    && e.to == image_id
                    && self.item(e.from).is_some_and(|item| &item.kind == b"rgan")
            })
            .map(|e| e.from)
    }

    /// Read a region item and resolve its ordered mask IDs and implicit sizes.
    pub fn region_item(&self, id: u32) -> Result<RegionItem> {
        self.resolve_regions(id, false)
    }

    /// The 1.23.7 C view keeps the geometry of unresolved mask shapes when
    /// the entire mask group is absent. Such shapes have ID zero and no
    /// decodable image. An explicit broken target is still an error.
    #[doc(hidden)]
    pub fn region_item_for_libheif(&self, id: u32) -> Result<RegionItem> {
        self.resolve_regions(id, true)
    }

    /// Validate explicit positional mask groups before publishing a C
    /// document. Walk the geometry without copying polygons or inflating
    /// inline masks. Repeated extent ranges share a single work limit.
    #[doc(hidden)]
    pub fn check_libheif_mask_counts(&self) -> Result<()> {
        let mut remaining = MAX_ITEM_BYTES;
        for item in self.items().iter().filter(|item| &item.kind == b"rgan") {
            if let Some(count) = self.mask_reference_count(item.id) {
                let bytes = item_data(self.file, self.meta, item.id as usize, remaining)?;
                remaining = remaining.checked_sub(bytes.len()).ok_or(Error::Limit)?;
                RegionItem::parse_mode::<true>(&bytes, &mut std::iter::repeat_n(1, count))?;
            }
        }
        Ok(())
    }

    fn resolve_regions(&self, id: u32, compatible: bool) -> Result<RegionItem> {
        let item = self.item(id).ok_or(Error::Missing("region item"))?;
        if item.protected || &item.kind != b"rgan" {
            return Err(Error::Unsupported("region item"));
        }
        let data = item_data(self.file, self.meta, id as usize, MAX_ITEM_BYTES)?;
        if compatible && self.mask_reference_count(id).is_none() {
            return RegionItem::parse(&data, &mut std::iter::repeat(0));
        }
        let mut ids = self
            .references()
            .filter(|e| e.from == id && &e.kind == b"mask")
            .map(|e| e.to);
        let mut result = RegionItem::parse(&data, &mut ids)?;
        if !compatible && ids.next().is_some() {
            return Err(Error::Invalid("extra mask reference"));
        }
        for region in &mut result.regions {
            if let Region::ReferencedMask { size, item_id, .. } = region {
                let image = self.item(*item_id).ok_or(Error::Missing("mask image"))?;
                if !image.is_mask || image.protected {
                    return Err(Error::Invalid("mask image"));
                }
                if size.0 == 0 || size.1 == 0 {
                    let (w, h) = self.region_properties(*item_id)?.size;
                    if size.0 == 0 {
                        size.0 = w
                    }
                    if size.1 == 0 {
                        size.1 = h
                    }
                }
            }
        }
        Ok(result)
    }

    /// Determine the decoder from the mask's leaves, independently of the
    /// primary brand. Resolve the whole graph before dispatching to a codec.
    pub fn mask_codec(&self, id: u32) -> Result<[u8; 4]> {
        let item = self
            .item(id)
            .filter(|i| i.is_mask && !i.protected && !i.is_auxiliary && !i.is_thumbnail)
            .ok_or(Error::Invalid("mask reference"))?;
        match &item.kind {
            b"mski" | b"av01" | b"hvc1" => Ok(item.kind),
            b"grid" | b"iden" => self
                .derived_image(id)?
                .nodes()
                .first()
                .map(|n| n.item.kind)
                .ok_or(Error::Missing("mask input")),
            b"iovl" => Ok(self.overlay_image(id)?.codec()),
            _ => Err(Error::Unsupported("mask codec")),
        }
    }

    /// Extract an inline mask or a raw `mski` mask. For references to
    /// coded pictures use the codec adapter's `decode_region_mask`.
    pub fn region_mask(&self, region: &Region) -> Result<MaskImage> {
        match region {
            Region::InlineMask { .. } => region.expand_inline_mask(),
            Region::ReferencedMask { item_id, .. } => self.mask_image(*item_id),
            _ => Err(Error::Invalid("not a mask region")),
        }
    }
}

fn check_points(count: usize, closed: bool, remaining: &mut usize) -> Result<()> {
    if count < if closed { 3 } else { 2 } {
        return Err(Error::Invalid("region point count"));
    }
    *remaining = remaining.checked_sub(count).ok_or(Error::Limit)?;
    Ok(())
}

impl RegionItem {
    fn parse(data: &[u8], ids: &mut impl Iterator<Item = u32>) -> Result<Self> {
        Self::parse_mode::<false>(data, ids)
    }

    fn parse_mode<const SCAN: bool>(
        data: &[u8],
        ids: &mut impl Iterator<Item = u32>,
    ) -> Result<Self> {
        let mut r = Reader(data);
        if r.uint(1)? != 0 {
            return Err(Error::Unsupported("region version"));
        }
        let n = match r.uint(1)? {
            0 => 2,
            1 => 4,
            _ => return Err(Error::Unsupported("region flags")),
        };
        let size =
            |r: &mut Reader<'_>| -> Result<Size> { Ok((r.uint(n)? as u32, r.uint(n)? as u32)) };
        let signed = |v: u32| {
            if n == 2 {
                i32::from(v as i16)
            } else {
                v as i32
            }
        };
        let point = |r: &mut Reader<'_>| -> Result<Point> {
            let (x, y) = size(r)?;
            Ok((signed(x), signed(y)))
        };
        let reference_size = size(&mut r)?;
        if reference_size.0 == 0 || reference_size.1 == 0 {
            return Err(Error::Invalid("region reference size"));
        }
        let count = r.uint(1)?;
        let mut regions = Vec::with_capacity(if SCAN { 0 } else { count });
        let mut remaining = MAX_POINTS;
        let mut mask_budget = MAX_ITEM_BYTES;
        for _ in 0..count {
            let kind = r.uint(1)?;
            let region = match kind {
                0 => Region::Point(point(&mut r)?),
                1 => Region::Rectangle {
                    origin: point(&mut r)?,
                    size: size(&mut r)?,
                },
                2 => Region::Ellipse {
                    center: point(&mut r)?,
                    radii: size(&mut r)?,
                },
                3 | 6 => {
                    let len = r.uint(n)?;
                    check_points(len, kind == 3, &mut remaining)?;
                    if len > r.0.len() / (2 * n) {
                        return Err(Error::Truncated);
                    }
                    if SCAN {
                        r.take(2 * n * len)?;
                        continue;
                    }
                    let pts = (0..len)
                        .map(|_| point(&mut r))
                        .collect::<Result<Vec<_>>>()?;
                    if kind == 3 {
                        Region::Polygon(pts)
                    } else {
                        Region::Polyline(pts)
                    }
                }
                4 => Region::ReferencedMask {
                    origin: point(&mut r)?,
                    size: size(&mut r)?,
                    item_id: ids.next().ok_or(Error::Missing("mask reference"))?,
                },
                5 => {
                    let origin = point(&mut r)?;
                    let size = size(&mut r)?;
                    let expected = pixels(size)?.div_ceil(8);
                    mask_budget = mask_budget.checked_sub(expected).ok_or(Error::Limit)?;
                    let data = match r.uint(1)? {
                        0 if SCAN => {
                            r.take(expected)?;
                            continue;
                        }
                        0 => r.take(expected)?.to_vec(),
                        1 => {
                            // mask_coding_parameters is always 32 bits, even for narrow geometry.
                            let len = r.uint(4)?;
                            let bytes = r.take(len)?;
                            if SCAN {
                                continue;
                            }
                            let unpacked =
                                crate::TextCompression::Deflate.unpack(bytes, expected)?;
                            if unpacked.len() != expected {
                                return Err(Error::Invalid("deflate mask length"));
                            }
                            unpacked
                        }
                        _ => return Err(Error::Unsupported("mask coding method")),
                    };
                    Region::InlineMask { origin, size, data }
                }
                _ => return Err(Error::Unsupported("region geometry")),
            };
            if !SCAN {
                regions.push(region);
            }
        }
        r.end()?;
        Ok(Self {
            reference_size,
            regions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_mask_primary() {
        let mut mask = MaskImage {
            width: 13,
            height: 7,
            bits: 8,
            bytes: (0..91).collect(),
        };
        let encoded = mask.encode_primary().unwrap();
        let index = ImageIndex::parse(&encoded).unwrap();
        assert_eq!(index.mask_geometry(1).unwrap(), ((13, 7), (13, 7), 8));
        assert_eq!(index.mask_image(1).unwrap(), mask);
        mask.bytes.pop();
        assert!(mask.encode_primary().is_err());
        mask.bits = 16;
        mask.bytes.resize(182, 0);
        assert!(mask.encode_primary().is_err());
    }

    #[test]
    fn bounded_region_payloads_and_missing_refs() {
        let valid = [
            0, 0, 0, 64, 0, 32, 2, 5, 255, 254, 0, 1, 0, 5, 0, 3, 0, 0x83, 0x62, 0, 0, 4, 0, 5,
        ];
        let parse = |data: &[u8]| RegionItem::parse(data, &mut std::iter::empty());
        let item = parse(&valid).unwrap();
        assert_eq!(item.regions[1], Region::Point((4, 5)));
        assert!(matches!(
            item.regions[0],
            Region::InlineMask {
                origin: (-2, 1),
                ..
            }
        ));
        for n in 0..valid.len() {
            assert!(parse(&valid[..n]).is_err())
        }
        for (i, b) in [
            (0, 1),
            (1, 2),
            (3, 0),
            (6, 1),
            (7, 7),
            (7, 4),
            (13, 0),
            (16, 1),
        ] {
            let mut bad = valid;
            bad[i] = b;
            assert!(parse(&bad).is_err(), "offset {i}");
        }
        let mut wide = vec![0, 1, 0, 0, 0, 64, 0, 0, 0, 64, 1, 3];
        wide.extend_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(parse(&wide), Err(Error::Limit));
        assert_eq!(pixels((u32::MAX, u32::MAX)), Err(Error::Limit));
    }
}
