// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    Error, ImageIndex, MAX_ITEM_BYTES, MAX_POINTS, MaskImage, Reader, Region, RegionItem, Result,
    check_points, pixels,
};
use crate::item::{
    MAX_ITEMS, MAX_PROPERTIES, children, required, unique, visit_associations, visit_locations,
};
use crate::{
    ItemMetadata, TextItem,
    annotations::terminated,
    item::annotations::{Properties, managed},
};
use crate::{MaskCompression, TextCompression, writer::Writer};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
enum ReferenceEdit<'a> {
    Add([u8; 4], u32, &'a [u32]),
    Remove {
        kind: [u8; 4],
        child: u32,
        master: u32,
        discard: bool,
    },
}

// The parsed index validated each group and the requested edge is unique.
// Copy original 16- or 32-bit target words without reordering the others.
fn remove_master(
    w: &mut Writer,
    kind: &[u8; 4],
    payload: &[u8],
    version: u8,
    child: u32,
    master: u32,
) -> Result<bool> {
    let width = if version == 0 { 2 } else { 4 };
    let mut r = Reader(payload);
    if r.uint(width)? as u32 != child {
        return Ok(false);
    }
    let count = r.uint(2)?;
    for i in 0..count {
        if r.uint(width)? as u32 != master {
            continue;
        }
        if count > 1 {
            let start = w.start(kind);
            w.0.extend_from_slice(&payload[..width]);
            w.u16((count - 1) as u16);
            w.0.extend_from_slice(&payload[width + 2..width + 2 + i * width]);
            w.0.extend_from_slice(r.0);
            w.end(start);
        }
        return Ok(true);
    }
    Ok(false)
}

impl RegionItem {
    fn encode(&self, budget: usize, compression: MaskCompression) -> Result<(Vec<u8>, Vec<u16>)> {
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
                        match compression {
                            MaskCompression::None => {
                                w.0.push(0);
                                w.0.extend_from_slice(data);
                            }
                            MaskCompression::Deflate => {
                                let bytes = TextCompression::Deflate.pack(data)?;
                                w.0.push(1);
                                w.u32(bytes.len() as u32);
                                w.0.extend(bytes);
                            }
                        }
                    }
                }
            }
        }
        Ok((w.0, refs))
    }
}

struct PropertyAddition<'a> {
    id: u32,
    kind: [u8; 4],
    payload: &'a [u8],
    essential: bool,
}

struct Addition {
    id: u16,
    data: Vec<u8>,
    mime: Option<(String, TextCompression)>,
    mask: Option<(u32, u32, u8)>,
    targets: Vec<u16>,
    refs: Vec<u16>,
}

mod directory;
mod exif;
mod import;
mod preserve;
mod tiles;
use import::Imported;

/// Edit regions, masks and captions in a self-contained image or movie cover.
/// Rebuilds the item tables and copies compressed data without transcoding.
/// By default existing IDs are preserved. Files with ISO alternative or pyramid groups
/// allow edits to existing items only in the default mode. Directory-only
/// rewrites also allow inserting items with non-conflicting entity IDs.
/// External data, protected items
/// and unknown top-level boxes cannot be relocated by this writer.
pub struct RegionWriter<'a> {
    index: ImageIndex<'a>,
    directory: directory::Edits,
    additions: Vec<Addition>,
    replacements: BTreeMap<u16, Addition>,
    imported: BTreeMap<u16, Imported>,
    tiles: BTreeMap<u16, tiles::Edit>,
    metadata_headers: BTreeMap<u16, Vec<u8>>,
    updates: BTreeMap<u32, Properties>,
    cameras: BTreeMap<u32, Properties>,
    remaining: usize,
    // Only directory edits use this path. Existing media remain in their
    // original boxes, including bytes shared by a cover and movie samples.
    preserve: Option<usize>,
    groups: EntityGroups,
}

#[derive(Default)]
struct EntityGroups {
    ids: BTreeSet<usize>,
    members: BTreeSet<usize>,
}

// Renumbering needs fully resolved, item-only groups. Directory-only edits
// copy the group list verbatim and can also retain opaque groups. Reserve
// every referenced entity number, including other namespaces and dangling
// members, so attaching metadata cannot accidentally bind an existing ID.
fn check_groups(index: &ImageIndex<'_>, groups: &[u8], preserve: bool) -> Result<EntityGroups> {
    let mut ids = BTreeSet::new();
    let mut reserved = BTreeSet::new();
    let mut left = MAX_ITEMS;
    for group in children(groups) {
        let group = group?;
        if !preserve && !matches!(&group.kind, b"altr" | b"pymd") {
            return Err(Error::Unsupported("region entity group"));
        }
        let mut r = Reader(group.payload);
        r.full(0, 0)?;
        let id = r.uint(4)?;
        if id == 0 || !ids.insert(id) {
            return Err(Error::Invalid("entity group ID"));
        }
        let count = r.uint(4)?;
        left = left.checked_sub(count).ok_or(Error::Limit)?;
        if (&group.kind == b"altr" && count < 2) || (&group.kind == b"ster" && count != 2) {
            return Err(Error::Invalid("entity group size"));
        }
        let mut members = BTreeSet::new();
        for _ in 0..count {
            let target = r.uint(4)?;
            if target == 0 || !members.insert(target) {
                return Err(Error::Invalid("entity group member"));
            }
            if &group.kind == b"altr"
                && !index.item(target as u32).is_some_and(|i| {
                    i.is_image || &i.kind == b"tmap" || (preserve && &i.kind == b"sato")
                })
            {
                return Err(Error::Invalid("alternative group member"));
            }
            if preserve {
                reserved.insert(target);
            }
        }
        if matches!(&group.kind, b"altr" | b"ster") {
            r.end()?;
        }
    }
    index.iso_rendition_order()?;
    index.pyramids()?;
    Ok(EntityGroups {
        ids,
        members: reserved,
    })
}

impl<'a> RegionWriter<'a> {
    pub fn new(file: &'a [u8]) -> Result<Self> {
        Self::open(file, false)
    }
    // GPAC also wrote avis movies with a single untitled still but no
    // pitm. Only permit this during a track-only edit, without adding a pitm.
    pub(crate) fn open(file: &'a [u8], track_only: bool) -> Result<Self> {
        Self::open_mode(file, track_only, None)
    }

    /// Edit a self-contained file without repacketizing its tracks. This
    /// includes covers of fragmented movies. Limit both the output file and
    /// the sum of the referenced item extents, including aliases.
    pub fn preserving_media(file: &'a [u8], limit: usize) -> Result<Self> {
        Self::open_mode(file, false, Some(limit.min(MAX_ITEM_BYTES)))
    }

    fn open_mode(file: &'a [u8], track_only: bool, preserve: Option<usize>) -> Result<Self> {
        let remaining = preserve
            .unwrap_or(MAX_ITEM_BYTES)
            .checked_sub(file.len())
            .ok_or(Error::Limit)?;
        let index = match ImageIndex::parse(file) {
            Ok(index) => index,
            Err(e) if track_only => {
                let still = crate::PrimaryItem::avis_still(file)?.ok_or(e)?;
                ImageIndex::from_meta(
                    file,
                    crate::item::picture_metadata(file)?,
                    still.id as usize,
                )?
            }
            Err(e) => return Err(e),
        };
        if index.items().iter().any(|i| i.protected || i.id > 65535) {
            return Err(Error::Unsupported("region source items"));
        }
        for b in children(file) {
            let tag = b?.kind;
            if !matches!(&tag, b"ftyp" | b"meta" | b"mdat" | b"free" | b"moov")
                && !(preserve.is_some()
                    && matches!(
                        &tag,
                        b"moof"
                            | b"styp"
                            | b"sidx"
                            | b"mfra"
                            | b"skip"
                            | b"wide"
                            | b"emsg"
                            | b"prft"
                    ))
            {
                return Err(Error::Unsupported("region file layout"));
            }
        }
        if preserve.is_some() {
            if let Some(dinf) = unique(index.meta, b"dinf")? {
                preserve::check_local_references(dinf)?;
            }
        }
        for b in children(index.meta) {
            let b = b?;
            if &b.kind == b"dinf" && preserve.is_some() {
                continue;
            }
            if !matches!(
                &b.kind,
                b"hdlr"
                    | b"pitm"
                    | b"iloc"
                    | b"iinf"
                    | b"iprp"
                    | b"iref"
                    | b"idat"
                    | b"free"
                    | b"grpl"
            ) {
                return Err(Error::Unsupported("region metadata layout"));
            }
        }
        let groups = unique(index.meta, b"grpl")?
            .map(|g| check_groups(&index, g, preserve.is_some()))
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            index,
            directory: directory::Edits::default(),
            additions: Vec::new(),
            replacements: BTreeMap::new(),
            imported: BTreeMap::new(),
            tiles: BTreeMap::new(),
            metadata_headers: BTreeMap::new(),
            updates: BTreeMap::new(),
            cameras: BTreeMap::new(),
            remaining,
            preserve,
            groups,
        })
    }

    fn append(&mut self, mut entry: Addition) -> Result<u32> {
        if self.index.items().len() + self.additions.len() >= MAX_ITEMS {
            return Err(Error::Limit);
        }
        let last = self.index.items().last().ok_or(Error::Missing("image"))?.id;
        let mut id = self.additions.last().map_or(last, |e| u32::from(e.id)) + 1;
        if self.preserve.is_some() {
            while self.groups.ids.contains(&(id as usize))
                || self.groups.members.contains(&(id as usize))
            {
                id += 1;
            }
        }
        entry.id = u16::try_from(id).map_err(|_| Error::Limit)?;
        self.remaining = self
            .remaining
            .checked_sub(entry.data.len())
            .ok_or(Error::Limit)?;
        self.additions.push(entry);
        Ok(id)
    }

    /// Replace the item's camera parameters without changing the other
    /// properties. An empty calibration clears both. The caller must use
    /// the same pre-transform pixel coordinate system as the source.
    pub fn set_camera_calibration(
        &mut self,
        id: u32,
        calibration: &crate::CameraCalibration,
    ) -> Result<()> {
        self.index
            .item(id)
            .filter(|i| i.is_image)
            .ok_or(Error::Missing("image"))?;
        let size = |p: &Properties| p.iter().map(|(_, d)| d.len()).sum::<usize>();
        let props = calibration.properties().to_vec();
        self.remaining = (self.remaining + self.cameras.get(&id).map_or(0, size))
            .checked_sub(size(&props))
            .ok_or(Error::Limit)?;
        self.cameras.insert(id, props);
        Ok(())
    }

    /// Replace the TAI, GIMI and projection properties together. Shared
    /// properties remain attached to images that were not edited.
    pub fn set_item_metadata(&mut self, id: u32, item: &ItemMetadata) -> Result<()> {
        self.index
            .item(id)
            .filter(|i| i.is_image)
            .ok_or(Error::Missing("image"))?;
        let props = item.encode()?;
        let size = |p: &Properties| p.iter().map(|(_, d)| d.len()).sum::<usize>();
        self.remaining = (self.remaining + self.updates.get(&id).map_or(0, size))
            .checked_sub(size(&props))
            .ok_or(Error::Limit)?;
        self.updates.insert(id, props);
        Ok(())
    }

    /// Append a hidden metadata item, optionally with a cdsc reference.
    /// An image ID of zero denotes an independent item. Unlike captions,
    /// a MIME metadata block need not contain UTF-8 text.
    #[doc(hidden)]
    pub fn add_metadata_block(
        &mut self,
        image_id: u32,
        kind: [u8; 4],
        label: &[u8],
        encoding: &[u8],
        data: Vec<u8>,
    ) -> Result<u32> {
        let targets = if image_id == 0 {
            Vec::new()
        } else {
            self.targets(&[image_id])?
        };
        if data.is_empty() || label.contains(&0) || encoding.contains(&0) {
            return Err(Error::Invalid("metadata block"));
        }
        let extra = label
            .len()
            .checked_add(encoding.len())
            .ok_or(Error::Limit)?;
        if extra > self.remaining || data.len() > self.remaining - extra {
            return Err(Error::Limit);
        }
        let mut suffix = kind.to_vec();
        suffix.push(0); // item_name
        if matches!(&kind, b"mime" | b"uri ") {
            suffix.extend_from_slice(label);
            suffix.push(0);
        }
        if &kind == b"mime" {
            suffix.extend_from_slice(encoding);
            suffix.push(0);
        }
        let id = self.append(Addition {
            id: 0,
            mime: None,
            mask: None,
            targets,
            refs: Vec::new(),
            data,
        })?;
        self.remaining -= extra;
        self.metadata_headers.insert(id as u16, suffix);
        Ok(id)
    }

    /// Share one nonempty UTF-8 annotation between one or more existing images.
    pub fn add_text(&mut self, image_ids: &[u32], text: &TextItem) -> Result<u32> {
        self.add_text_with_compression(image_ids, text, TextCompression::None)
    }

    pub fn add_text_with_compression(
        &mut self,
        image_ids: &[u32],
        text: &TextItem,
        compression: TextCompression,
    ) -> Result<u32> {
        let targets = self.targets(image_ids)?;
        let mime = &text.content_type;
        let lang = text.language.as_deref().unwrap_or("");
        // A zero-length iloc extent would mean "through end of file".
        if mime.is_empty()
            || mime.eq_ignore_ascii_case("image/jpeg")
            || text.text.is_empty()
            || mime.contains('\0')
            || text.text.contains('\0')
            || text.language.as_deref() == Some("")
        {
            return Err(Error::Invalid("text annotation"));
        }
        let extra = mime.len() + lang.len();
        if extra > self.remaining || text.text.len() > self.remaining - extra {
            return Err(Error::Limit);
        }
        let mut props = Vec::new();
        if text.language.is_some() {
            let mut data = vec![0; 4];
            data.extend(terminated(lang)?);
            props.push((*b"elng", data));
        }
        let data = compression.pack(text.text.as_bytes())?;
        if data.len() > self.remaining - extra {
            return Err(Error::Limit);
        }
        let id = self.append(Addition {
            id: 0,
            mime: Some((mime.clone(), compression)),
            mask: None,
            targets,
            refs: Vec::new(),
            data,
        })?;
        self.remaining -= extra;
        if !props.is_empty() {
            self.updates.insert(id, props);
        }
        Ok(id)
    }

    /// Replace an existing text item, retaining its ID and every text target.
    pub fn replace_text(
        &mut self,
        id: u32,
        text: &TextItem,
        compression: TextCompression,
    ) -> Result<()> {
        self.index.text_compression(id)?;
        let targets = self.existing_targets(id, b"text")?;
        let new = self.add_text_with_compression(&targets, text, compression)?;
        let props = self.updates.remove(&new).unwrap_or_default();
        self.updates.insert(id, props);
        self.replace_last(id);
        Ok(())
    }

    /// Replace the geometry and mask list of one shared region item.
    pub fn replace_regions(
        &mut self,
        id: u32,
        item: &RegionItem,
        compression: MaskCompression,
    ) -> Result<()> {
        if !self.index.item(id).is_some_and(|i| &i.kind == b"rgan") {
            return Err(Error::Missing("region item"));
        }
        let targets = self.existing_targets(id, b"cdsc")?;
        self.add_regions_with_compression(&targets, item, compression)?;
        self.replace_last(id);
        Ok(())
    }

    fn existing_targets(&self, id: u32, kind: &[u8; 4]) -> Result<Vec<u32>> {
        if self.replacements.contains_key(&(id as u16)) {
            return Err(Error::Invalid("duplicate replacement"));
        }
        Ok(self
            .index
            .references()
            .filter(|e| e.from == id && &e.kind == kind)
            .map(|e| e.to)
            .collect())
    }

    fn replace_last(&mut self, id: u32) {
        let mut a = self.additions.pop().expect("just appended");
        a.id = id as u16;
        // The original text/cdsc groups remain in the source reference table.
        a.targets.clear();
        self.replacements.insert(a.id, a);
    }

    /// Allocate a hidden 8- or 16-bit mski image and return its item ID.
    pub fn add_mask(&mut self, mask: MaskImage) -> Result<u32> {
        mask.validate()?;
        self.append(Addition {
            id: 0,
            mime: None,
            mask: Some((mask.width, mask.height, mask.bits)),
            data: mask.bytes,
            targets: vec![],
            refs: vec![],
        })
    }

    /// Attach one annotation to one or more existing images. Mask references
    /// may point to previous `add_mask` results or existing non-primary images.
    pub fn add_regions(&mut self, image_ids: &[u32], item: &RegionItem) -> Result<u32> {
        self.add_regions_with_compression(image_ids, item, MaskCompression::None)
    }

    /// Apply the coding method to every inline bitmap in the group.
    pub fn add_regions_with_compression(
        &mut self,
        image_ids: &[u32],
        item: &RegionItem,
        compression: MaskCompression,
    ) -> Result<u32> {
        let targets = self.targets(image_ids)?;
        self.add_validated_regions(targets, item, compression)
    }

    fn targets(&self, image_ids: &[u32]) -> Result<Vec<u16>> {
        if image_ids.is_empty() || image_ids.len() > MAX_ITEMS {
            return Err(Error::Invalid("annotation targets"));
        }
        let mut targets = Vec::new();
        for &id in image_ids {
            if !self.index.item(id).is_some_and(|i| i.is_image) || targets.contains(&(id as u16)) {
                return Err(Error::Invalid("annotation target"));
            }
            targets.push(id as u16);
        }
        Ok(targets)
    }

    fn add_validated_regions(
        &mut self,
        targets: Vec<u16>,
        item: &RegionItem,
        compression: MaskCompression,
    ) -> Result<u32> {
        let (data, refs) = item.encode(self.remaining, compression)?;
        for &id in &refs {
            let existing = self
                .index
                .item(u32::from(id))
                .is_some_and(|i| i.is_image && i.id != self.index.primary_id());
            if targets.contains(&id)
                || (!existing
                    && !self.imported.contains_key(&id)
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
            mime: None,
            mask: None,
            targets,
            refs,
        })
    }

    fn properties(
        &self,
        w: &mut Writer,
        extra: Option<PropertyAddition<'_>>,
        removed: Option<u32>,
    ) -> Result<()> {
        let iprp = required(self.index.meta, b"iprp")?;
        let ip = w.start(b"iprp");
        for b in children(iprp) {
            if !matches!(&b?.kind, b"ipma" | b"ipco") {
                return Err(Error::Unsupported("property box"));
            }
        }
        let mut links = BTreeMap::new();
        let mut retained = BTreeSet::new();
        let mut replaced = BTreeSet::new();
        let mut pending = Vec::new();
        visit_associations(iprp, |id, a| {
            // Properties can belong to the stereo pair itself. A number that
            // occurs only as a group member is not a declared property owner.
            let group = self.preserve.is_some() && self.groups.ids.contains(&(id as usize));
            if links.contains_key(&id) || (!group && self.index.item(id).is_none()) {
                return Err(Error::Invalid("annotation ipma"));
            }
            a.for_each(|_, _| Ok(()))?;
            let mut r = Reader(a.fields);
            let mut fields = Vec::new();
            let flag = 1 << (8 * a.bytes - 1);
            let mut ordinal = 0;
            while !r.0.is_empty() {
                let value = r.uint(a.bytes)?;
                if value == 0 {
                    continue;
                }
                let idx = value & (flag - 1);
                let prop = a.props[idx - 1].ok_or(Error::Invalid("property"))?;
                ordinal += 1;
                if Some(id) == removed {
                    replaced.insert(idx);
                    continue;
                }
                if let Some(replacement) = self.directory.display.get(&(id, ordinal)) {
                    replaced.insert(idx);
                    if let Some(data) = replacement {
                        pending.push((id, fields.len(), prop.kind, data));
                        // The final index follows the retained shared entries.
                        fields.push(if value & flag != 0 { 128 } else { 0 });
                    }
                    continue;
                }
                if self.cameras.contains_key(&id) && crate::capture::camera_property(prop) {
                    continue;
                }
                if self.updates.contains_key(&id)
                    && (if self.replacements.contains_key(&(id as u16)) {
                        &prop.kind == b"elng"
                    } else {
                        managed(prop)
                    })
                {
                    continue;
                }
                retained.insert(idx);
                fields.push(idx as u8 | if value & flag != 0 { 128 } else { 0 });
            }
            links.insert(id, fields);
            Ok(())
        })?;
        if let Some(id) = removed {
            links.remove(&id);
        }
        let pc = w.start(b"ipco");
        let mut n = 0;
        let mut mapping = [0; MAX_PROPERTIES + 1];
        for (i, b) in children(required(iprp, b"ipco")?).enumerate() {
            let b = b?;
            if i >= MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            if (replaced.contains(&(i + 1))
                || managed(b)
                || &b.kind == b"elng"
                || (!self.cameras.is_empty() && crate::capture::camera_property(b)))
                && !retained.contains(&(i + 1))
            {
                continue;
            }
            n += 1;
            mapping[i + 1] = n as u8;
            w.leaf(&b.kind, b.payload);
        }
        for fields in links.values_mut() {
            for value in fields {
                *value = (*value & 128) | mapping[(*value & 127) as usize];
            }
        }
        for (id, position, kind, data) in pending {
            n += 1;
            if n > MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            w.leaf(&kind, data);
            let fields = links
                .get_mut(&id)
                .ok_or(Error::Missing("display association"))?;
            fields[position] |= n as u8;
        }
        for (&id, props) in self.updates.iter().chain(&self.cameras) {
            for (kind, bytes) in props {
                n += 1;
                if n > MAX_PROPERTIES {
                    return Err(Error::Limit);
                }
                w.leaf(kind, bytes);
                links.entry(id).or_default().push(n as u8);
            }
        }
        for ((id, kind), payload) in &self.directory.added {
            n += 1;
            if n > MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            w.leaf(kind, payload);
            links.entry(*id).or_default().push(n as u8);
        }
        if let Some(prop) = extra {
            n += 1;
            if n > MAX_PROPERTIES {
                return Err(Error::Limit);
            }
            w.leaf(&prop.kind, prop.payload);
            let index = n as u8 | if prop.essential { 128 } else { 0 };
            links.entry(prop.id).or_default().push(index);
        }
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
                let base = n as u8;
                links.insert(u32::from(a.id), vec![base + 1, 128 | (base + 2), base + 3]);
                n += 3;
            }
        }
        self.write_imported(w, &mut links, n)?;
        w.end(pc);
        let pa = w.start(b"ipma");
        let wide = links.keys().any(|&id| id > u32::from(u16::MAX));
        w.u32(u32::from(wide) << 24);
        w.u32(links.len() as u32);
        for (id, fields) in links {
            if wide {
                w.u32(id);
            } else {
                w.u16(id as u16);
            }
            w.0.push(u8::try_from(fields.len()).map_err(|_| Error::Limit)?);
            w.0.extend(fields);
        }
        w.end(pa);
        w.end(ip);
        Ok(())
    }

    /// Emit a new file. Local mdat/idat extents are gathered and relocated.
    pub fn write(&self) -> Result<Vec<u8>> {
        self.write_with_track_metadata(&[])
    }

    /// Append one raw property to an existing item, preserving all earlier
    /// associations. The payload includes the user type for UUID properties.
    #[doc(hidden)]
    pub fn write_with_property(
        &self,
        id: u32,
        kind: [u8; 4],
        payload: &[u8],
        essential: bool,
    ) -> Result<Vec<u8>> {
        if self.index.item(id).is_none() {
            return Err(Error::Missing("item"));
        }
        if payload.len() > self.remaining {
            return Err(Error::Limit);
        }
        let prop = PropertyAddition {
            id,
            kind,
            payload,
            essential,
        };
        self.write_edits(&[], &[], None, None, Some(prop))
    }

    /// Append one item reference without changing the existing IDs or packets.
    #[doc(hidden)]
    pub fn write_with_reference(
        &self,
        kind: [u8; 4],
        from: u32,
        targets: &[u32],
    ) -> Result<Vec<u8>> {
        if self.index.item(from).is_none()
            || targets.is_empty()
            || targets
                .iter()
                .any(|&id| id == from || self.index.item(id).is_none())
        {
            return Err(Error::Invalid("item reference"));
        }
        if targets.len() > MAX_ITEMS || self.index.references().count() + targets.len() > MAX_ITEMS
        {
            return Err(Error::Limit);
        }
        self.write_edits(
            &[],
            &[],
            Some(ReferenceEdit::Add(kind, from, targets)),
            None,
            None,
        )
    }

    /// Remove one thumbnail (`thmb`) or auxiliary (`auxl`) association.
    /// Other owners, item IDs, hidden flags and compressed media are
    /// preserved. A formerly visible child with no remaining parents can
    /// become a top-level image. A premultiplied master requires a pixel
    /// conversion before removing its coverage, so this edit is rejected.
    pub fn write_without_image_reference(
        &self,
        kind: [u8; 4],
        child: u32,
        master: u32,
    ) -> Result<Vec<u8>> {
        if !matches!(&kind, b"auxl" | b"thmb")
            || !self.index.item(child).is_some_and(|i| i.is_image)
            || !self.index.item(master).is_some_and(|i| i.is_image)
        {
            return Err(Error::Invalid("image reference"));
        }
        let mut matches = 0;
        for edge in self.index.references() {
            if edge.kind == kind && edge.from == child && edge.to == master {
                matches += 1;
            }
            if &kind == b"auxl" && &edge.kind == b"prem" && edge.from == master && edge.to == child
            {
                return Err(Error::Unsupported("premultiplied auxiliary removal"));
            }
        }
        if matches != 1 {
            return Err(Error::Invalid("missing or duplicate image reference"));
        }
        self.write_edits(
            &[],
            &[],
            Some(ReferenceEdit::Remove {
                kind,
                child,
                master,
                discard: false,
            }),
            None,
            None,
        )
    }

    /// Detach one metadata block from an image. Other owners of a shared block
    /// keep its ID, properties and compressed bytes. The last owner's removal
    /// discards the item and its associations. Directory-only edits preserve
    /// the media suffix (including any unreferenced bytes in mdat). This is
    /// not a secure erase. Use a freshly opened writer for the next edit.
    pub fn write_without_metadata_block(&self, image_id: u32, block: u32) -> Result<Vec<u8>> {
        if !self.index.item(image_id).is_some_and(|i| i.is_image)
            || !self
                .index
                .item(block)
                .is_some_and(|i| !i.is_image && matches!(&i.kind, b"mime" | b"Exif" | b"uri "))
        {
            return Err(Error::Invalid("metadata owner or type"));
        }
        let mut owners = BTreeSet::new();
        for edge in self.index.references() {
            if edge.to == block || (edge.from == block && &edge.kind != b"cdsc") {
                return Err(Error::Unsupported("metadata with other references"));
            }
            if edge.from == block
                && (!self.index.item(edge.to).is_some_and(|i| i.is_image)
                    || !owners.insert(edge.to))
            {
                return Err(Error::Invalid("metadata reference"));
            }
        }
        if !owners.remove(&image_id) {
            return Err(Error::Invalid("missing metadata reference"));
        }
        if owners.is_empty()
            && (self.groups.members.contains(&(block as usize))
                || self.groups.ids.contains(&(block as usize))
                || self.replacements.contains_key(&(block as u16))
                || self.updates.contains_key(&block))
        {
            return Err(Error::Unsupported("metadata in use"));
        }
        self.write_edits(
            &[],
            &[],
            Some(ReferenceEdit::Remove {
                kind: *b"cdsc",
                child: block,
                master: image_id,
                discard: owners.is_empty(),
            }),
            None,
            None,
        )
    }

    /// Replace a terminated infe name while retaining the type-specific suffix.
    #[doc(hidden)]
    pub fn write_with_name(&self, id: u32, name: &[u8]) -> Result<Vec<u8>> {
        if self.index.item(id).is_none() || name.contains(&0) {
            return Err(Error::Invalid("item name"));
        }
        if name.len() > self.remaining {
            return Err(Error::Limit);
        }
        self.write_edits(&[], &[], None, Some((id, name)), None)
    }

    /// Also replace complete track annotations by real track ID. Repack all
    /// original media packets without decoding. Auxiliary streams become contiguous.
    pub fn write_with_track_metadata(
        &self,
        edits: &[(u32, &crate::TrackMetadata)],
    ) -> Result<Vec<u8>> {
        self.write_edits(edits, &[], None, None, None)
    }

    /// Replace complete outgoing track reference lists while editing the cover.
    /// See [crate::SequenceMovie::rewrite_references] for ordering and restrictions.
    pub fn write_with_track_references(
        &self,
        tracks: &[(u32, &[crate::SequenceReference])],
    ) -> Result<Vec<u8>> {
        self.write_edits(&[], tracks, None, None, None)
    }

    fn write_edits(
        &self,
        edits: &[(u32, &crate::TrackMetadata)],
        tracks: &[(u32, &[crate::SequenceReference])],
        reference: Option<ReferenceEdit<'_>>,
        rename: Option<(u32, &[u8])>,
        extra: Option<PropertyAddition<'_>>,
    ) -> Result<Vec<u8>> {
        let index = &self.index;
        let removed = match reference {
            Some(ReferenceEdit::Remove {
                child,
                discard: true,
                ..
            }) => Some(child),
            _ => None,
        };
        let mut w = Writer(Vec::new());
        self.write_type(&mut w)?;
        let meta = w.start(b"meta");
        w.u32(0);
        w.leaf(b"hdlr", required(index.meta, b"hdlr")?);
        if let Some(data) = unique(index.meta, b"dinf")? {
            w.leaf(b"dinf", data);
        }
        self.write_primary(&mut w)?;
        if let Some(groups) = unique(index.meta, b"grpl")? {
            // Entity groups reference IDs, never offsets. Do not introduce
            // additional item IDs in the group's shared numbering space.
            if self.preserve.is_none() && !self.additions.is_empty() {
                return Err(Error::Unsupported("adding items to grouped image"));
            }
            w.leaf(b"grpl", groups);
        }
        let ii = w.start(b"iinf");
        let mut info = Reader(required(index.meta, b"iinf")?);
        let (v, _) = info.full(1, 0)?;
        info.uint(if v == 1 { 4 } else { 2 })?;
        w.u32(0);
        w.u16((index.items().len() + self.additions.len() - usize::from(removed.is_some())) as u16);
        for b in children(info.0) {
            let b = b?;
            let mut r = Reader(b.payload);
            let (version, _) = r.full(3, 1)?;
            let id = r.uint(if version == 3 { 4 } else { 2 })? as u16;
            if removed == Some(u32::from(id)) {
                continue;
            }
            if let Some((_, name)) = rename.filter(|(target, _)| *target == u32::from(id)) {
                if version < 2 || &b.kind != b"infe" {
                    return Err(Error::Unsupported("item name layout"));
                }
                r.take(6)?;
                let prefix = b.payload.len() - r.0.len();
                crate::annotations::string(&mut r)?;
                let start = w.start(b"infe");
                w.0.extend_from_slice(&b.payload[..prefix]);
                w.0.extend_from_slice(name);
                w.0.push(0);
                w.0.extend_from_slice(r.0);
                w.end(start);
            } else if let Some((mime, encoding)) =
                self.replacements.get(&id).and_then(|a| a.mime.as_ref())
            {
                r.take(6)?;
                crate::annotations::string(&mut r)?;
                let start = w.start(b"infe");
                w.0.extend_from_slice(&b.payload[..b.payload.len() - r.0.len()]);
                w.0.extend(terminated(mime)?);
                w.0.extend(terminated(encoding.encoding())?);
                w.end(start);
            } else {
                w.leaf(&b.kind, b.payload);
            }
        }
        for a in &self.additions {
            let pos = w.start(b"infe");
            w.u32(0x02000001);
            w.u16(a.id);
            w.u16(0);
            if let Some(header) = self.metadata_headers.get(&a.id) {
                w.0.extend_from_slice(header);
            } else if let Some((mime, compression)) = &a.mime {
                w.0.extend_from_slice(b"mime\0");
                w.0.extend_from_slice(mime.as_bytes());
                w.0.push(0);
                w.0.extend_from_slice(compression.encoding().as_bytes());
                w.0.push(0);
            } else if let Some(import) = self.imported.get(&a.id) {
                w.0.extend(import.kind);
                w.0.push(0);
            } else {
                w.0.extend_from_slice(if a.mask.is_some() { b"mski" } else { b"rgan" });
                w.0.push(0);
            }
            w.end(pos);
        }
        w.end(ii);
        self.properties(&mut w, extra, removed)?;
        let ir = w.start(b"iref");
        let mut old = Reader(unique(index.meta, b"iref")?.unwrap_or(&[0; 4]));
        let (v, _) = old.full(1, 0)?;
        w.u32(u32::from(v) << 24);
        for b in children(old.0) {
            let b = b?;
            if &b.kind == b"mask"
                && self
                    .replacements
                    .contains_key(&(Reader(b.payload).uint(if v == 0 { 2 } else { 4 })? as u16))
            {
                continue;
            }
            if let Some(ReferenceEdit::Remove {
                kind,
                child,
                master,
                ..
            }) = reference
            {
                if b.kind == kind && remove_master(&mut w, &kind, b.payload, v, child, master)? {
                    continue;
                }
            }
            w.leaf(&b.kind, b.payload);
        }
        let id_field = |w: &mut Writer, id: u16| {
            if v == 0 {
                w.u16(id)
            } else {
                w.u32(u32::from(id))
            }
        };
        if let Some(ReferenceEdit::Add(kind, from, targets)) = reference {
            let entry = w.start(&kind);
            id_field(&mut w, from as u16);
            w.u16(targets.len() as u16);
            for &id in targets {
                id_field(&mut w, id as u16);
            }
            w.end(entry);
        }
        for a in self.additions.iter().chain(self.replacements.values()) {
            for (kind, ids) in [
                (if a.mime.is_some() { b"text" } else { b"cdsc" }, &a.targets),
                (
                    if self.imported.contains_key(&a.id) {
                        b"dimg"
                    } else {
                        b"mask"
                    },
                    &a.refs,
                ),
            ] {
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
        if w.0.len() == ir + 12 {
            w.0.truncate(ir);
        } else {
            w.end(ir);
        }
        if let Some(limit) = self.preserve {
            if !edits.is_empty()
                || !tracks.is_empty()
                || !self.tiles.is_empty()
                || !self.imported.is_empty()
            {
                return Err(Error::Unsupported(
                    "media replacement during directory edit",
                ));
            }
            return self.finish_directory(w, meta, limit, removed);
        }
        let mut budget = MAX_ITEM_BYTES;
        let mut packets = Vec::new();
        let mut packet_budget = MAX_ITEM_BYTES;
        let mut seen = BTreeSet::new();
        visit_locations(index.meta, |id, loc| {
            if !seen.insert(id) || index.item(id as u32).is_none() {
                return Err(Error::Invalid("region location"));
            }
            let source = loc.load(index.file, index.meta, &mut budget)?;
            if removed == Some(id as u32) {
                return Ok(());
            }
            let packet = if let Some(a) = self.replacements.get(&(id as u16)) {
                std::borrow::Cow::Borrowed(a.data.as_slice())
            } else if let Some(edit) = self.tiles.get(&(id as u16)) {
                edit.apply(index, id as u32, &source, packet_budget)?
            } else {
                source
            };
            packet_budget = packet_budget
                .checked_sub(packet.len())
                .ok_or(Error::Limit)?;
            packets.push((id as u16, packet));
            Ok(())
        })?;
        for a in &self.additions {
            if !a.data.is_empty() {
                packets.push((a.id, std::borrow::Cow::Borrowed(&a.data)));
            }
        }
        if self
            .replacements
            .keys()
            .chain(self.tiles.keys())
            .any(|id| !seen.contains(&usize::from(*id)))
        {
            return Err(Error::Missing("annotation location"));
        }
        // Legacy AVIF Alpha needs byte identity (not just equal contents)
        // between both first samples and their corresponding still items.
        let movie = unique(index.file, b"moov")?
            .map(|_| crate::SequenceMovie::parse(index.file))
            .transpose()?;
        let mut first = Vec::new();
        let mut patches = BTreeMap::<u32, Vec<usize>>::new();
        if let Some(movie) = &movie {
            for t in movie.tracks() {
                first.push((t.id, movie.samples(t.id)?[0].bytes));
            }
        }
        let iloc = w.start(b"iloc");
        w.u32(0);
        w.u16(0x4400);
        w.u16(packets.len() as u16);
        let mut start = w.0.len() + 14 * packets.len() + 8;
        let mut separate = Vec::new();
        for (id, packet) in &packets {
            w.u16(*id);
            w.u16(0);
            w.u16(1);
            if let Some((track, _)) = first
                .iter()
                .find(|(_, s)| std::ptr::eq(*s, packet.as_ref()))
            {
                patches.entry(*track).or_default().push(w.0.len());
                w.u32(0);
                w.u32(packet.len() as u32);
                continue;
            }
            separate.push(packet);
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
        for packet in separate {
            w.0.extend_from_slice(packet)
        }
        if w.0.len() == data + 8 {
            w.0.truncate(data);
        } else {
            w.end(data);
        }
        if let Some(movie) = movie {
            return movie.rewrite_after_cover(w, edits, tracks, patches);
        }
        if !edits.is_empty() || !tracks.is_empty() {
            return Err(Error::Missing("moov"));
        }
        Ok(w.0)
    }
}
