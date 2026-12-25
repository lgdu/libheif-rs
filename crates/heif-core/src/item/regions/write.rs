// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MAX_POINTS, MaskImage, Reader, Region, RegionItem, Result,
    check_points, pixels,
};
use crate::item::{
    MAX_ITEMS, MAX_PROPERTIES, children, required, unique, visit_associations, visit_locations,
};
use crate::writer::Writer;
use std::collections::BTreeSet;

impl RegionItem {
    fn encode(&self, budget: usize) -> Result<(Vec<u8>, Vec<u16>)> {
        let size = self.reference_size;
        if size.0 == 0 || size.1 == 0 || self.regions.is_empty() {
            return Err(Error::Invalid("empty region item"));
        }
        let count = u8::try_from(self.regions.len()).map_err(|_| Error::Limit)?;
        let mut refs = Vec::new();
        let mut remaining = MAX_POINTS;
        let wide_size = |(w, h)| w > 65535u32 || h > 65535u32;
        let wide_point =
            |&(x, y): &(i32, i32)| i16::try_from(x).is_err() || i16::try_from(y).is_err();
        let mut wide = wide_size(size);
        let mut masks = 0;
        for region in &self.regions {
            wide |= match region {
                Region::Point(p) => wide_point(p),
                Region::Polygon(pts) | Region::Polyline(pts) => {
                    check_points(
                        pts.len(),
                        matches!(region, Region::Polygon(_)),
                        &mut remaining,
                    )?;
                    pts.len() > 65535 || pts.iter().any(wide_point)
                }
                Region::Rectangle { origin, size }
                | Region::Ellipse {
                    center: origin,
                    radii: size,
                }
                | Region::InlineMask { origin, size, .. }
                | Region::ReferencedMask { origin, size, .. } => {
                    if let Region::InlineMask { data, .. } = region {
                        if pixels(*size)?.div_ceil(8) != data.len() {
                            return Err(Error::Invalid("inline mask length"));
                        }
                        masks += data.len();
                        if masks > budget {
                            return Err(Error::Limit);
                        }
                    }
                    if let Region::ReferencedMask { item_id, .. } = region {
                        refs.push(u16::try_from(*item_id).map_err(|_| Error::Limit)?);
                    }
                    wide_point(origin) || wide_size(*size)
                }
            }
        }
        let mut w = Writer(vec![0, u8::from(wide)]);
        let field = |w: &mut Writer, x: u32| if wide { w.u32(x) } else { w.u16(x as u16) };
        let pair = |w: &mut Writer, (x, y)| {
            field(w, x);
            field(w, y)
        };
        let point = |w: &mut Writer, (x, y): (i32, i32)| pair(w, (x as u32, y as u32));
        pair(&mut w, size);
        w.0.push(count);
        for r in &self.regions {
            w.0.push(match r {
                Region::Point(_) => 0,
                Region::Rectangle { .. } => 1,
                Region::Ellipse { .. } => 2,
                Region::Polygon(_) => 3,
                Region::ReferencedMask { .. } => 4,
                Region::InlineMask { .. } => 5,
                Region::Polyline(_) => 6,
            });
            match r {
                Region::Point(p) => point(&mut w, *p),
                Region::Polygon(pts) | Region::Polyline(pts) => {
                    field(&mut w, pts.len() as u32);
                    for p in pts {
                        point(&mut w, *p)
                    }
                }
                Region::Rectangle { origin, size }
                | Region::Ellipse {
                    center: origin,
                    radii: size,
                }
                | Region::InlineMask { origin, size, .. }
                | Region::ReferencedMask { origin, size, .. } => {
                    point(&mut w, *origin);
                    pair(&mut w, *size);
                    if let Region::InlineMask { data, .. } = r {
                        w.0.push(0);
                        w.0.extend_from_slice(data);
                    }
                }
            }
        }
        Ok((w.0, refs))
    }
}

struct Addition {
    id: u16,
    data: Vec<u8>,
    mask: Option<(u32, u32, u8)>,
    targets: Vec<u16>,
    refs: Vec<u16>,
}

/// Append regions and uncompressed masks to a self-contained still file.
/// Rebuilds the item tables and copies compressed data without transcoding.
/// Existing IDs are preserved. Movie offsets, external data, protected items
/// and unknown top-level boxes cannot be relocated by this writer.
pub struct RegionWriter<'a> {
    index: ImageIndex<'a>,
    additions: Vec<Addition>,
    remaining: usize,
}

impl<'a> RegionWriter<'a> {
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let remaining = MAX_ITEM_BYTES.checked_sub(file.len()).ok_or(Error::Limit)?;
        let index = ImageIndex::parse(file)?;
        if index.items().iter().any(|i| i.protected || i.id > 65535) {
            return Err(Error::Unsupported("region source items"));
        }
        for b in children(file) {
            if !matches!(&b?.kind, b"ftyp" | b"meta" | b"mdat" | b"free") {
                return Err(Error::Unsupported("region file layout"));
            }
        }
        for b in children(index.meta) {
            if !matches!(
                &b?.kind,
                b"hdlr" | b"pitm" | b"iloc" | b"iinf" | b"iprp" | b"iref" | b"idat" | b"free"
            ) {
                return Err(Error::Unsupported("region metadata layout"));
            }
        }
        Ok(Self {
            index,
            additions: Vec::new(),
            remaining,
        })
    }

    fn append(&mut self, mut entry: Addition) -> Result<u32> {
        if self.index.items().len() + self.additions.len() >= MAX_ITEMS {
            return Err(Error::Limit);
        }
        let id = self.index.items().last().ok_or(Error::Missing("image"))?.id
            + self.additions.len() as u32
            + 1;
        entry.id = u16::try_from(id).map_err(|_| Error::Limit)?;
        self.remaining = self
            .remaining
            .checked_sub(entry.data.len())
            .ok_or(Error::Limit)?;
        self.additions.push(entry);
        Ok(id)
    }

    /// Allocate a hidden 8- or 16-bit mski image and return its item ID.
    pub fn add_mask(&mut self, mask: MaskImage) -> Result<u32> {
        mask.validate()?;
        self.append(Addition {
            id: 0,
            mask: Some((mask.width, mask.height, mask.bits)),
            data: mask.bytes,
            targets: vec![],
            refs: vec![],
        })
    }

    /// Attach one annotation to one or more existing images. Mask references
    /// may point to previous `add_mask` results or existing non-primary images.
    pub fn add_regions(&mut self, image_ids: &[u32], item: &RegionItem) -> Result<u32> {
        if image_ids.is_empty() || image_ids.len() > MAX_ITEMS {
            return Err(Error::Invalid("region targets"));
        }
        let mut targets = Vec::new();
        for &id in image_ids {
            if !self.index.item(id).is_some_and(|i| i.is_image) || targets.contains(&(id as u16)) {
                return Err(Error::Invalid("region target"));
            }
            targets.push(id as u16);
        }
        let (data, refs) = item.encode(self.remaining)?;
        for &id in &refs {
            let existing = self
                .index
                .item(u32::from(id))
                .is_some_and(|i| i.is_image && i.id != self.index.primary_id());
            if targets.contains(&id)
                || (!existing
                    && !self
                        .additions
                        .iter()
                        .any(|a| a.id == id && a.mask.is_some()))
            {
                return Err(Error::Invalid("region mask reference"));
            }
        }
        self.append(Addition {
            id: 0,
            data,
            mask: None,
            targets,
            refs,
        })
    }

    fn properties(&self, w: &mut Writer) -> Result<()> {
        let iprp = required(self.index.meta, b"iprp")?;
        let ip = w.start(b"iprp");
        for b in children(iprp) {
            if !matches!(&b?.kind, b"ipma" | b"ipco") {
                return Err(Error::Unsupported("property box"));
            }
        }
        let pc = w.start(b"ipco");
        let mut n = 0;
        for b in children(required(iprp, b"ipco")?) {
            let b = b?;
            n += 1;
            if n > MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            w.leaf(&b.kind, b.payload);
        }
        let mut masks = Vec::new();
        for a in &self.additions {
            if let Some((width, height, bits)) = a.mask {
                if n + 3 > MAX_PROPERTIES {
                    return Err(Error::Limit);
                }
                let pos = w.start(b"ispe");
                w.u32(0);
                w.u32(width);
                w.u32(height);
                w.end(pos);
                w.leaf(b"mskC", &[0, 0, 0, 0, bits]);
                w.leaf(b"pixi", &[0, 0, 0, 0, 1, bits]);
                masks.push((a.id, n as u8));
                n += 3;
            }
        }
        w.end(pc);
        let pa = w.start(b"ipma");
        w.u32(0);
        w.u32(0);
        let mut seen = BTreeSet::new();
        visit_associations(iprp, |id, a| {
            if !seen.insert(id) || self.index.item(id).is_none() {
                return Err(Error::Invalid("region ipma"));
            }
            a.for_each(|_, _| Ok(()))?;
            w.u16(id as u16);
            w.0.push((a.fields.len() / a.bytes) as u8);
            let mut r = Reader(a.fields);
            while !r.0.is_empty() {
                let value = r.uint(a.bytes)?;
                let flag = 1 << (8 * a.bytes - 1);
                w.0.push((value & (flag - 1)) as u8 | if value & flag != 0 { 128 } else { 0 });
            }
            Ok(())
        })?;
        w.patch(pa + 12, seen.len() + masks.len());
        for (id, n) in masks {
            w.u16(id);
            w.0.extend_from_slice(&[3, n + 1, 128 | (n + 2), n + 3]);
        }
        w.end(pa);
        w.end(ip);
        Ok(())
    }

    /// Emit a new file. Local mdat/idat extents are gathered and relocated.
    pub fn write(&self) -> Result<Vec<u8>> {
        let index = &self.index;
        let mut w = Writer(Vec::new());
        w.leaf(b"ftyp", required(index.file, b"ftyp")?);
        let meta = w.start(b"meta");
        w.u32(0);
        for kind in [b"hdlr", b"pitm"] {
            w.leaf(kind, required(index.meta, kind)?)
        }
        let ii = w.start(b"iinf");
        let mut info = Reader(required(index.meta, b"iinf")?);
        let (v, _) = info.full(1, 0)?;
        info.uint(if v == 1 { 4 } else { 2 })?;
        w.u32(0);
        w.u16((index.items().len() + self.additions.len()) as u16);
        w.0.extend_from_slice(info.0);
        for a in &self.additions {
            let pos = w.start(b"infe");
            w.u32(0x02000001);
            w.u16(a.id);
            w.u16(0);
            w.0.extend_from_slice(if a.mask.is_some() { b"mski" } else { b"rgan" });
            w.0.push(0);
            w.end(pos);
        }
        w.end(ii);
        self.properties(&mut w)?;
        let ir = w.start(b"iref");
        let mut old = Reader(unique(index.meta, b"iref")?.unwrap_or(&[0; 4]));
        let (v, _) = old.full(1, 0)?;
        w.u32(u32::from(v) << 24);
        w.0.extend_from_slice(old.0);
        let id_field = |w: &mut Writer, id: u16| {
            if v == 0 {
                w.u16(id)
            } else {
                w.u32(u32::from(id))
            }
        };
        for a in &self.additions {
            for (kind, ids) in [(b"cdsc", &a.targets), (b"mask", &a.refs)] {
                if ids.is_empty() {
                    continue;
                }
                let pos = w.start(kind);
                id_field(&mut w, a.id);
                w.u16(ids.len() as u16);
                for &id in ids {
                    id_field(&mut w, id)
                }
                w.end(pos);
            }
        }
        w.end(ir);
        let mut budget = MAX_ITEM_BYTES;
        let mut packets = Vec::new();
        let mut seen = BTreeSet::new();
        visit_locations(index.meta, |id, loc| {
            if !seen.insert(id) || index.item(id as u32).is_none() {
                return Err(Error::Invalid("region location"));
            }
            packets.push((id as u16, loc.load(index.file, index.meta, &mut budget)?));
            Ok(())
        })?;
        for a in &self.additions {
            packets.push((a.id, std::borrow::Cow::Borrowed(&a.data)));
        }
        let iloc = w.start(b"iloc");
        w.u32(0);
        w.u16(0x4400);
        w.u16(packets.len() as u16);
        let mut start = w.0.len() + 14 * packets.len() + 8;
        for (id, packet) in &packets {
            w.u16(*id);
            w.u16(0);
            w.u16(1);
            w.u32(start as u32);
            w.u32(packet.len() as u32);
            start = start
                .checked_add(packet.len())
                .filter(|n| *n <= MAX_ITEM_BYTES)
                .ok_or(Error::Limit)?;
        }
        w.end(iloc);
        w.end(meta);
        w.0.try_reserve_exact(start - w.0.len())
            .map_err(|_| Error::Limit)?;
        let data = w.start(b"mdat");
        for (_, packet) in packets {
            w.0.extend_from_slice(&packet)
        }
        w.end(data);
        Ok(w.0)
    }
}
