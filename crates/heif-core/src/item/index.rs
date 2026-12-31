// SPDX-License-Identifier: LGPL-3.0-or-later
//! Read-only index for a single file's image collection.
use super::{
    Error, MAX_ITEMS, PrimaryItem, Reader, Result, children, id_size, is_alpha_type, is_depth_type,
    metadata, required, unique, visit_items,
};

mod huawei;
pub use huawei::HuaweiGainMap;

/// One item in the file's item information table (`iinf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemInfo {
    pub id: u32,
    pub kind: [u8; 4],
    pub hidden: bool,
    pub protected: bool,
    /// A recognised image kind, regardless of local decoder support.
    pub is_image: bool,
    /// This item is the source of a `thmb` reference.
    pub is_thumbnail: bool,
    /// This item is the source of an `auxl` reference.
    pub is_auxiliary: bool,
    /// The target of a region annotation's `mask` reference.
    pub is_mask: bool,
}

impl ItemInfo {
    /// A visible image that is not a thumbnail, auxiliary image or referenced mask.
    pub fn is_top_level(&self) -> bool {
        self.is_image && !self.hidden && !self.is_thumbnail && !self.is_auxiliary && !self.is_mask
    }
}

/// One directed item reference. For `thmb` and `auxl`, `from` is the child
/// and `to` is the image to which the child is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemReference {
    pub kind: [u8; 4],
    pub from: u32,
    pub to: u32,
}

// Store only the validated span of each iref child box. Up to 1000 groups
// of 1000 target IDs need no per-edge allocations.
#[derive(Debug)]
struct Group<'a> {
    kind: [u8; 4],
    from: u32,
    width: usize,
    targets: &'a [u8],
}

#[derive(Default)]
struct AuxiliaryIds {
    alpha: Option<u32>,
    depth: Option<u32>,
    others: Vec<u32>,
}

impl Group<'_> {
    fn edges(&self) -> impl Iterator<Item = ItemReference> + '_ {
        self.targets.chunks_exact(self.width).map(|target| {
            let mut bytes = [0; 4];
            bytes[4 - self.width..].copy_from_slice(target);
            ItemReference {
                kind: self.kind,
                from: self.from,
                to: u32::from_be_bytes(bytes),
            }
        })
    }
}

/// A bounded index of items, image roles and references in an in-memory file.
/// Parsing does not read image extents, decode pixels or follow dependencies.
/// Image data and properties are checked on demand by [`Self::resolve`].
#[derive(Debug)]
pub struct ImageIndex<'a> {
    pub(super) file: &'a [u8],
    pub(super) meta: &'a [u8],
    primary_id: u32,
    items: Vec<ItemInfo>,
    groups: Vec<Group<'a>>,
    pub(super) libheif_grid_alpha: bool,
}

impl<'a> ImageIndex<'a> {
    /// Index version 2/3 item descriptions with 16- or 32-bit IDs. A visible
    /// primary image is required. Duplicate IDs and dangling references fail.
    pub fn parse(file: &'a [u8]) -> Result<Self> {
        let (meta, primary_id) = metadata(file)?;
        Self::from_meta(file, meta, primary_id)
    }

    /// Inspect an upstream C client directory before resolving image data.
    /// A null handler carries no primary image. A grid may name unavailable
    /// tiles. A hidden, non-primary identity with one missing nonzero
    /// input also remains addressable by ID. Both fail at pixel resolution.
    /// Normal Rust reads continue to use the strict [Self::parse] contract.
    #[doc(hidden)]
    pub fn parse_for_libheif(file: &'a [u8]) -> Result<Self> {
        let (meta, primary) = match metadata(file) {
            Err(Error::Unsupported("metadata handler")) => {
                let mut data = Reader(required(file, b"meta")?);
                data.full(0, 0)?;
                let mut h = Reader(required(data.0, b"hdlr")?);
                h.full(0, 0)?;
                h.take(4)?;
                if &h.fourcc()? != b"null" || unique(data.0, b"pitm")?.is_some() {
                    return Err(Error::Unsupported("metadata handler"));
                }
                h.take(12)?;
                (data.0, 0)
            }
            other => other?,
        };
        Self::read_meta(file, meta, primary, None, true)
    }

    /// Match the serial C decoder when combining alpha attached to
    /// individual colour tiles. The canvas uses the first tile's prem
    /// flag and the original samples. Missing components still fail.
    /// Keep other item and reference checks unchanged.
    #[doc(hidden)]
    pub fn use_libheif_grid_alpha(&mut self) {
        self.libheif_grid_alpha = true;
    }

    pub(super) fn from_meta(file: &'a [u8], meta: &'a [u8], primary_id: usize) -> Result<Self> {
        Self::read_meta(file, meta, primary_id, None, false)
    }

    // A provisional index is private. The Huawei path must validate and
    // isolate all vendor auxiliaries before resolving either image.
    pub(super) fn diagnostic_index(file: &'a [u8]) -> Result<(Self, usize)> {
        let (meta, primary) = metadata(file)?;
        let mut count = 0;
        let index = Self::read_meta(file, meta, primary, Some(&mut count), false)?;
        Ok((index, count))
    }

    fn read_meta(
        file: &'a [u8],
        meta: &'a [u8],
        primary_id: usize,
        mime_count: Option<&mut usize>,
        directory: bool,
    ) -> Result<Self> {
        let mut index = Self {
            file,
            meta,
            primary_id: primary_id as u32,
            items: Vec::new(),
            groups: Vec::new(),
            libheif_grid_alpha: directory,
        };
        visit_items(required(meta, b"iinf")?, |v, flags, id, mut r| {
            if v < 2 {
                return Err(Error::Unsupported("legacy item information"));
            }
            if id == 0 && !(directory && primary_id != 0) {
                return Err(Error::Invalid("item id"));
            }
            let protected = r.uint(2)? != 0;
            let kind = r.fourcc()?;
            if id == 0 && &kind != b"mski" {
                return Err(Error::Invalid("item id"));
            }
            let name_end =
                r.0.iter()
                    .position(|&b| b == 0)
                    .ok_or(Error::Invalid("item name"))?;
            // As in libheif's ImageItem::alloc_for_infe_box. The MIME
            // content type follows the null-terminated item name.
            let is_image = match &kind {
                b"mime" => r.0[name_end + 1..].starts_with(b"image/jpeg\0"),
                b"av01" | b"hvc1" | b"avc1" | b"vvc1" | b"jpeg" | b"j2k1" | b"lhv1" | b"unci"
                | b"mski" | b"grid" | b"iovl" | b"iden" | b"tili" => true,
                _ => false,
            };
            index.items.try_reserve(1).map_err(|_| Error::Limit)?;
            index.items.push(ItemInfo {
                id: id as u32,
                kind,
                hidden: flags != 0,
                protected,
                is_image,
                is_thumbnail: false,
                is_auxiliary: false,
                is_mask: false,
            });
            Ok(())
        })?;
        index.items.sort_unstable_by_key(|item| item.id);
        if index.items.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(Error::Invalid("duplicate item id"));
        }
        if primary_id == 0 {
            if index.items.iter().any(|i| i.is_image) {
                return Err(Error::Invalid("null image handler"));
            }
            super::visit_locations(meta, |id, loc| {
                if loc.external != 0 || loc.method > 1 || index.item(id as u32).is_none() {
                    return Err(Error::Invalid("metadata location"));
                }
                Ok(())
            })?;
        } else {
            let primary = index
                .item(index.primary_id)
                .ok_or(Error::Missing("primary item entry"))?;
            if !primary.is_image || primary.hidden {
                return Err(Error::Invalid("primary image"));
            }
        }
        if let Some(iref) = unique(meta, b"iref")? {
            index.read_references(iref, mime_count, directory)?;
        }
        Ok(index)
    }

    fn read_references(
        &mut self,
        data: &'a [u8],
        mut mime_count: Option<&mut usize>,
        directory: bool,
    ) -> Result<()> {
        let mut r = Reader(data);
        let (version, _) = r.full(1, 0)?;
        let width = id_size(version == 1);
        for child in children(r.0) {
            let child = child?;
            let mut r = Reader(child.payload);
            let from = r.uint(width)? as u32;
            let count = r.uint(2)?;
            if count == 0 {
                return Err(Error::Invalid("empty item reference"));
            }
            if count > MAX_ITEMS {
                return Err(Error::Limit);
            }
            let group = Group {
                kind: child.kind,
                from,
                width,
                targets: r.take(count * width)?,
            };
            r.end()?;
            let source = self
                .position(from)
                .ok_or(Error::Invalid("reference source"))?;
            let thumbnail = &child.kind == b"thmb";
            let auxiliary = &child.kind == b"auxl";
            // Preserve an auxiliary linked to the colour image even if
            // the writer also lists an Exif item in the same auxl group.
            let shared = auxiliary
                && &self.items[source].kind == b"av01"
                && group.edges().any(|e| e.to == self.primary_id);
            for edge in group.edges() {
                if edge.from == edge.to {
                    return Err(Error::Invalid("self reference"));
                }
                let Some(target) = self.item(edge.to) else {
                    let owner = &self.items[source];
                    let deferred = &owner.kind == b"grid"
                        || (&owner.kind == b"iden"
                            && owner.hidden
                            && owner.id != self.primary_id
                            && count == 1
                            && edge.to != 0);
                    if directory && &child.kind == b"dimg" && deferred {
                        continue;
                    }
                    return Err(Error::Invalid("reference target"));
                };
                // A tone-mapped rendition can share auxiliary images with
                // its base image. Do not expose tmap as a decodable master.
                let valid_target = target.is_image
                    || (auxiliary && &target.kind == b"tmap")
                    || (shared && &target.kind == b"Exif");
                if (thumbnail || auxiliary) && (!self.items[source].is_image || !valid_target) {
                    if auxiliary
                        && edge.to == self.primary_id
                        && &self.items[source].kind == b"mime"
                    {
                        if let Some(count) = mime_count.as_deref_mut() {
                            *count += 1;
                            continue;
                        }
                    }
                    return Err(Error::Invalid("image reference"));
                }
            }
            if &child.kind == b"mask" && &self.items[source].kind == b"rgan" {
                for edge in group.edges() {
                    let pos = self.position(edge.to).ok_or(Error::Missing("mask item"))?;
                    if !self.items[pos].is_image || edge.to == self.primary_id {
                        return Err(Error::Invalid("region mask target"));
                    }
                    self.items[pos].is_mask = true;
                }
            }
            self.items[source].is_thumbnail |= thumbnail;
            self.items[source].is_auxiliary |= auxiliary;
            self.groups.try_reserve(1).map_err(|_| Error::Limit)?;
            self.groups.push(group);
        }
        // Resolve classification only after scanning every group, so a
        // thumbnail chain is rejected regardless of box order.
        for edge in self.references().filter(|e| &e.kind == b"thmb") {
            if self.item(edge.to).is_some_and(|item| item.is_thumbnail) {
                return Err(Error::Invalid("thumbnail of thumbnail"));
            }
        }
        Ok(())
    }

    fn position(&self, id: u32) -> Option<usize> {
        self.items.binary_search_by_key(&id, |item| item.id).ok()
    }

    /// Visit the bounded iloc table without materializing any payloads.
    ///
    /// The C stream adapter relocates the two big-endian offset fields when
    /// making a compact local view. Arguments are item ID, extent count, method,
    /// start (absolute for method 0, idat-relative for method 1), declared
    /// length, base bytes and relative-offset bytes. Length 0 extends to EOF.
    /// The caller must check the ranges against the actual data source.
    #[doc(hidden)]
    pub fn visit_extents(
        &self,
        mut visit: impl FnMut(u32, usize, usize, usize, usize, &[u8], &[u8]) -> Result<()>,
    ) -> Result<()> {
        super::visit_locations(self.meta, |item, loc| {
            if loc.external != 0 {
                return Err(Error::Unsupported("external data reference"));
            }
            let origin = Reader(loc.base).uint(loc.base.len())?;
            let mut r = Reader(loc.extents);
            for _ in 0..loc.num {
                r.take(loc.index)?;
                let offset = r.take(loc.off)?;
                let start = origin
                    .checked_add(Reader(offset).uint(loc.off)?)
                    .ok_or(Error::Limit)?;
                let length = r.uint(loc.len)?;
                visit(
                    item as u32,
                    loc.num,
                    loc.method,
                    start,
                    length,
                    loc.base,
                    offset,
                )?;
            }
            Ok(())
        })
    }

    pub(super) fn mask_reference_count(&self, id: u32) -> Option<usize> {
        self.groups
            .iter()
            .filter(|g| g.from == id && g.kind == *b"mask")
            .map(|g| g.targets.len() / g.width)
            .min()
    }

    /// Keep each iref box separate, including repeated targets and their order.
    #[doc(hidden)]
    pub fn reference_groups(&self, id: u32) -> impl Iterator<Item = ([u8; 4], Vec<u32>)> + '_ {
        self.groups
            .iter()
            .filter(move |g| g.from == id)
            .map(|g| (g.kind, g.edges().map(|e| e.to).collect()))
    }

    /// Read a single unprotected item without interpreting its content encoding.
    #[doc(hidden)]
    pub fn raw_item_data(&self, id: u32, limit: usize) -> Result<std::borrow::Cow<'a, [u8]>> {
        if self.item(id).ok_or(Error::Missing("item"))?.protected {
            return Err(Error::Unsupported("protected item"));
        }
        if self.primary_id == 0 {
            // The metadata handler accepts an explicitly empty extent.
            // A zero length on a coded image retains its usual EOF meaning.
            let mut empty = None;
            super::visit_locations(self.meta, |item, loc| {
                if item == id as usize {
                    if empty.is_some() {
                        return Err(Error::Invalid("duplicate location"));
                    }
                    empty = Some(
                        loc.num == 1
                            && loc.len != 0
                            && loc.method == 0
                            && loc.base.iter().chain(loc.extents).all(|&b| b == 0),
                    );
                }
                Ok(())
            })?;
            if empty == Some(true) {
                return Ok(std::borrow::Cow::Borrowed(&[]));
            }
        }
        super::read_item_data(
            self.file,
            self.meta,
            id as usize,
            limit.min(super::MAX_ITEM_BYTES),
            true,
            self.item(id).is_some_and(|i| &i.kind == b"iden"),
        )
    }

    /// Check ISO/IEC 23000-22 §7.3.11 for a selected image and its alpha
    /// dependencies. Files without the compatible brand retain HEIF rules.
    /// This checks ordering only, not the availability of coded samples.
    pub fn validate_miaf_derivations(&self, id: u32) -> Result<()> {
        if !crate::FileType::parse(self.file)
            .map_err(|_| Error::Invalid("file type"))?
            .compatible_brands()
            .any(|b| &b == b"miaf")
        {
            return Ok(());
        }
        // One work item per (image, allowed layers, previous identity).
        // A shared image may be legal as an overlay child but illegal as
        // a grid child, so caching by ID alone would be incorrect.
        let mut seen = [0u8; MAX_ITEMS];
        let mut pending = Vec::new();
        let mut enqueue = |id, layers: u8, identity, queue: &mut Vec<_>| -> Result<()> {
            let pos = self.position(id).ok_or(Error::Missing("derived input"))?;
            let bit = 1 << (layers * 2 + u8::from(identity));
            if seen[pos] & bit == 0 {
                seen[pos] |= bit;
                queue.try_reserve(1).map_err(|_| Error::Limit)?;
                queue.push((pos, layers, identity));
            }
            Ok(())
        };
        enqueue(id, 2, false, &mut pending)?;
        while let Some((pos, layers, identity)) = pending.pop() {
            let item = &self.items[pos];
            let next = match &item.kind {
                b"iden" if !identity => Some((layers, true)),
                b"iovl" if layers == 2 => Some((1, false)),
                b"grid" if layers >= 1 => Some((0, false)),
                b"iden" | b"grid" | b"iovl" => return Err(Error::Invalid("MIAF derivation order")),
                _ => None,
            };
            if let Some((layers, identity)) = next {
                for group in self
                    .groups
                    .iter()
                    .filter(|g| g.from == item.id && &g.kind == b"dimg")
                {
                    for edge in group.edges() {
                        enqueue(edge.to, layers, identity, &mut pending)?;
                    }
                }
            }
            // An alpha plane starts an independent chain, including on
            // a coded leaf. Other auxiliaries are not decoded with it.
            for alpha in self.auxiliary_images(item.id) {
                if self.auxiliary_type(alpha).is_ok_and(is_alpha_type) {
                    enqueue(alpha, 2, false, &mut pending)?;
                }
            }
        }
        Ok(())
    }

    /// All items, including metadata, in ascending item ID order.
    pub fn items(&self) -> &[ItemInfo] {
        &self.items
    }

    /// Look up an image or non-image item by ID.
    pub fn item(&self, id: u32) -> Option<&ItemInfo> {
        self.position(id).map(|i| &self.items[i])
    }

    /// Images in ascending ID order, including hidden and attached pictures.
    pub fn images(&self) -> impl Iterator<Item = &ItemInfo> {
        self.items.iter().filter(|item| item.is_image)
    }

    /// Visible standalone images, in ascending ID order.
    pub fn top_level_images(&self) -> impl Iterator<Item = &ItemInfo> {
        self.items.iter().filter(|item| item.is_top_level())
    }

    /// The ID selected by `pitm`.
    pub fn primary_id(&self) -> u32 {
        self.primary_id
    }

    /// References in file order. Repeated targets are preserved.
    pub fn references(&self) -> impl Iterator<Item = ItemReference> + '_ {
        self.groups.iter().flat_map(Group::edges)
    }

    // Look at group headers only. A file may contain many unrelated targets,
    // and a second dimg box must not silently extend a grid or identity.
    pub(super) fn derived_inputs(&self, id: u32) -> Result<impl Iterator<Item = u32> + '_> {
        self.derived_inputs_for(id, false)
    }

    pub(super) fn derived_inputs_for(
        &self,
        id: u32,
        allow_prem: bool,
    ) -> Result<impl Iterator<Item = u32> + '_> {
        let mut inputs = None;
        for group in self.groups.iter().filter(|g| g.from == id) {
            match &group.kind {
                b"prem" if allow_prem => {}
                b"base" | b"prem" => return Err(Error::Unsupported("dependent derived image")),
                b"dimg" if inputs.is_some() => return Err(Error::Invalid("duplicate dimg")),
                b"dimg" => inputs = Some(group),
                _ => {}
            }
        }
        Ok(inputs.into_iter().flat_map(Group::edges).map(|e| e.to))
    }

    // Preserve reference group boundaries. Two one-target dimg boxes
    // must not be interpreted as one ordered pair. Check only the tone
    // map of the requested base, independent of other image collections.
    pub(super) fn tmap_pair(&self) -> Result<Option<(u32, u32)>> {
        let mut pair = None;
        for group in &self.groups {
            if &group.kind != b"dimg" {
                continue;
            }
            let source = self.item(group.from).ok_or(Error::Missing("dimg source"))?;
            if &source.kind != b"tmap" || !group.edges().any(|edge| edge.to == self.primary_id) {
                continue;
            }
            if source.protected {
                return Err(Error::Unsupported("protected tmap"));
            }
            let mut targets = group.edges();
            let base = targets.next().ok_or(Error::Missing("tmap base"))?.to;
            let gain = targets.next().ok_or(Error::Missing("tmap gain map"))?.to;
            if base != self.primary_id || gain == base || targets.next().is_some() {
                return Err(Error::Invalid("tmap inputs"));
            }
            if pair.replace((source.id, gain)).is_some() {
                return Err(Error::Invalid("multiple tone maps"));
            }
        }
        if let Some((id, _)) = pair {
            if self
                .groups
                .iter()
                .filter(|e| e.from == id && &e.kind == b"dimg")
                .count()
                != 1
            {
                return Err(Error::Invalid("duplicate tmap references"));
            }
        }
        Ok(pair)
    }

    /// IDs of thumbnails attached to `id`, in reference order.
    pub fn thumbnails(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        self.references()
            .filter(move |e| &e.kind == b"thmb" && e.to == id)
            .map(|e| e.from)
    }

    /// IDs of auxiliary images attached to `id`, including alpha and depth.
    pub fn auxiliary_images(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        self.references()
            .filter(move |e| &e.kind == b"auxl" && e.to == id)
            .map(|e| e.from)
    }

    /// Return the type of an auxiliary child, excluding the NUL terminator
    /// and any subtype data. This reads properties without loading pixels.
    pub fn auxiliary_type(&self, id: u32) -> Result<&'a [u8]> {
        let item = self.image(id)?;
        if !item.is_auxiliary {
            return Err(Error::Invalid("not an auxiliary image"));
        }
        // Colour and orientation belong to the auxiliary, not the master.
        // Validate its ICC property without applying it to the primary.
        let mut extra = super::grid::GridProperties::default();
        let props = PrimaryItem::read_properties(self.meta, id, item.kind, Some(&mut extra))?;
        if props.width == 0
            && !(&item.kind == b"av01" && props.auxiliary_type.is_some_and(is_alpha_type))
        {
            return Err(Error::Missing("primary dimensions"));
        }
        props.auxiliary_type.ok_or(Error::Missing("auxiliary type"))
    }

    /// The alpha child of `id`, if present. Typed lookups validate all direct
    /// auxiliary links and the optional reverse `prem` link. Repeated links,
    /// ambiguous alpha or depth, and nested auxiliaries are rejected.
    pub fn alpha_image_id(&self, id: u32) -> Result<Option<u32>> {
        Ok(self.auxiliary_ids(id, false)?.alpha)
    }

    /// The depth child of `id`, with the same checks as [`Self::alpha_image_id`].
    /// No depth representation metadata or pixel data is decoded.
    pub fn depth_image_id(&self, id: u32) -> Result<Option<u32>> {
        Ok(self.auxiliary_ids(id, false)?.depth)
    }

    fn calibration_property(&self, id: u32, kind: [u8; 4]) -> Result<Option<&'a [u8]>> {
        self.image(id)?;
        let mut found = None;
        super::visit_associations(required(self.meta, b"iprp")?, |current, associations| {
            if current == id {
                associations.for_each(|p, _| {
                    if let Some(payload) = crate::depth::calibration_payload(p, kind) {
                        if found.replace(payload).is_some() {
                            return Err(Error::Invalid("duplicate calibration property"));
                        }
                    }
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Read the depth representation attached to the selected master. No
    /// depth image or no depth SEI yields None. Invalid metadata is an error.
    pub fn depth_representation(
        &self,
        master_id: u32,
    ) -> Result<Option<crate::DepthRepresentation>> {
        let Some(child) = self.depth_image_id(master_id)? else {
            return Ok(None);
        };
        let payload = self
            .calibration_property(child, *b"auxC")?
            .ok_or(Error::Missing("depth auxC"))?;
        let end = payload
            .get(4..)
            .ok_or(Error::Truncated)?
            .iter()
            .position(|&b| b == 0)
            .ok_or(Error::Invalid("depth URN"))?;
        crate::DepthRepresentation::from_aux_subtype(&payload[5 + end..])
    }

    /// Read this item's own `cmex` pose without inheriting another item's properties.
    pub fn camera_extrinsics(&self, id: u32) -> Result<Option<crate::CameraExtrinsics>> {
        self.calibration_property(id, *b"cmex")?
            .map(crate::CameraExtrinsics::from_cmex)
            .transpose()
    }

    /// Read this item's own camera model, never another item's intrinsics.
    /// Coordinates precede crop, rotation and mirror.
    pub fn camera_intrinsics(&self, id: u32) -> Result<Option<crate::CameraIntrinsics>> {
        self.calibration_property(id, *b"cmin")?
            .map(crate::CameraIntrinsics::from_cmin)
            .transpose()
    }

    /// All children except alpha and depth in reference order, with the same
    /// checks as [`Self::alpha_image_id`]. Use [`Self::auxiliary_type`] on the
    /// child IDs to distinguish application-specific types.
    pub fn other_auxiliary_images(&self, id: u32) -> Result<Vec<u32>> {
        Ok(self.auxiliary_ids(id, true)?.others)
    }

    fn auxiliary_ids(&self, id: u32, collect_others: bool) -> Result<AuxiliaryIds> {
        let master = self.image(id)?;
        let mut ids = AuxiliaryIds::default();
        let mut prem = None;
        // Index by validated table position, never by a file-supplied ID.
        #[derive(Clone, Copy)]
        enum Child {
            Flat,
            Layered,
        }
        let mut linked = [None; MAX_ITEMS];
        // Reuse of the same coded tile for both colour and coverage is
        // supported only for AVIF. Record HEVC colour tile IDs separately.
        let mut hevc_color = [false; MAX_ITEMS];
        for edge in self.references() {
            if &edge.kind == b"dimg" && edge.from == id {
                if let Some(pos) = self.position(edge.to) {
                    hevc_color[pos] = &self.items[pos].kind == b"hvc1";
                }
            }
            if &edge.kind == b"prem" && edge.from == id && prem.replace(edge.to).is_some() {
                return Err(Error::Invalid("duplicate prem reference"));
            }
            if &edge.kind != b"auxl" || edge.to != id {
                continue;
            }
            if master.is_auxiliary {
                return Err(Error::Unsupported("nested auxiliary image"));
            }
            let child = edge.from;
            let pos = self
                .position(child)
                .ok_or(Error::Invalid("reference source"))?;
            if linked[pos].is_some() {
                return Err(Error::Invalid("duplicate auxiliary reference"));
            }
            let ty = self.auxiliary_type(child)?;
            // Identity and nested-grid inputs are supported only by these
            // two roles. Their readers validate each complete graph later.
            linked[pos] = Some(if is_alpha_type(ty) || ty == super::gain::APPLE_GAIN {
                Child::Layered
            } else {
                Child::Flat
            });
            if is_alpha_type(ty) {
                if ids.alpha.replace(child).is_some() {
                    return Err(Error::Invalid("multiple alpha images"));
                }
            } else if is_depth_type(ty) {
                if ids.depth.replace(child).is_some() {
                    return Err(Error::Invalid("multiple depth images"));
                }
            } else if collect_others {
                ids.others.try_reserve(1).map_err(|_| Error::Limit)?;
                ids.others.push(child);
            }
        }
        if prem.is_some() && prem != ids.alpha {
            return Err(Error::Invalid("premultiplied alpha reference"));
        }
        // A gain map or an alpha image can itself be a grid.
        // Only classify its direct inputs. Never follow their extents
        // or recursively resolve dependencies when decoding the master.
        for edge in self.references() {
            let dependent = match &edge.kind {
                b"auxl" => edge.to,
                b"prem" | b"dimg" | b"base" => edge.from,
                _ => continue,
            };
            let Some(pos) = self.position(dependent).filter(|&i| linked[i].is_some()) else {
                continue;
            };
            let layered = matches!(linked[pos], Some(Child::Layered));
            if &edge.kind == b"dimg"
                && (&self.items[pos].kind == b"grid" || layered && &self.items[pos].kind == b"iden")
                && self.position(edge.to).is_some_and(|i| {
                    let tile = &self.items[i];
                    (Some(dependent) != ids.alpha || !hevc_color[i])
                        && !tile.protected
                        && !tile.is_auxiliary
                        && tile.id != id
                        && (matches!(&tile.kind, b"hvc1" | b"av01")
                            || layered && matches!(&tile.kind, b"grid" | b"iden"))
                })
            {
                continue;
            }
            return Err(Error::Unsupported("dependent auxiliary image"));
        }
        Ok(ids)
    }

    /// Resolve the primary image with the same limits as [`PrimaryItem::parse`].
    pub fn primary(&self) -> Result<PrimaryItem<'a>> {
        self.resolve(self.primary_id)
    }

    /// Copy the complete file, changing only the primary item ID in `pitm`.
    /// The input is untouched. The new primary must be a visible, unprotected,
    /// independent AV1 or HEVC image that fits the original 16- or 32-bit field.
    /// Outgoing references (including unknown kinds) and auxiliary images are
    /// unsupported. Checks item locations and configuration headers without decoding
    /// the bitstream or rewriting any other boxes. Files over 256 MiB are not
    /// copied.
    pub fn file_with_primary(&self, id: u32) -> Result<Vec<u8>> {
        if self.file.len() > super::MAX_ITEM_BYTES {
            return Err(Error::Limit);
        }
        let info = self.item(id).ok_or(Error::Missing("image item"))?;
        if !info.is_top_level() || info.protected || !matches!(&info.kind, b"av01" | b"hvc1") {
            return Err(Error::Unsupported("primary image candidate"));
        }
        // The meaning of an unknown outgoing reference may include a
        // dependency. Incoming references from thumbnails are harmless.
        if self.references().any(|edge| edge.from == id) {
            return Err(Error::Unsupported("primary image references"));
        }
        // metadata() already validated this full box and its exact ID length.
        let field = &required(self.meta, b"pitm")?[4..];
        if field.len() == 2 && id > u16::MAX as u32 {
            return Err(Error::Unsupported("primary id width"));
        }
        let image = self.resolve(id)?;
        if image.has_auxiliary || image.auxiliary_type.is_some() {
            return Err(Error::Unsupported("primary image with auxiliary"));
        }
        match (&image.kind, image.av1_config, image.hevc_config) {
            (b"av01", Some([0x81, _, _, _, ..]), None) => {}
            (b"hvc1", None, Some(config)) if config.len() >= 23 && config[0] == 1 => {}
            _ => return Err(Error::Invalid("primary image configuration")),
        }
        // Disjoint extents may have been assembled temporarily.
        drop(image);
        // field is a subslice of the original file, including for extended boxes.
        let start = field.as_ptr().addr() - self.file.as_ptr().addr();
        let mut copy = Vec::new();
        copy.try_reserve_exact(self.file.len())
            .map_err(|_| Error::Limit)?;
        copy.extend_from_slice(self.file);
        copy[start..start + field.len()].copy_from_slice(&id.to_be_bytes()[4 - field.len()..]);
        Ok(copy)
    }

    /// Resolve one image by ID. Explicit selection also permits hidden images.
    /// The result borrows the file, so it may outlive this index. Protected
    /// items and dependent images are unsupported. No references are followed
    /// or composited. The caller must still check the codec and transforms.
    pub fn resolve(&self, id: u32) -> Result<PrimaryItem<'a>> {
        let item = self.image(id)?;
        match PrimaryItem::resolve(self.file, self.meta, id as usize, item.kind) {
            Err(Error::Missing("primary dimensions"))
                if item.is_auxiliary && &item.kind == b"av01" =>
            {
                self.legacy_av1_alpha(id)
            }
            result => result,
        }
    }

    // Legacy movie binding requires one local extent at the very same
    // offset, not a copy of the same bytes elsewhere. Never assemble extents.
    pub(crate) fn shared_av1_item(&self, id: u32, sample: &[u8]) -> Result<PrimaryItem<'a>> {
        let info = self.image(id)?;
        if &info.kind != b"av01" || info.is_thumbnail || info.is_mask {
            return Err(Error::Invalid("legacy AVIF item"));
        }
        let mut found = false;
        super::visit_locations(self.meta, |item, location| {
            if item == id as usize {
                if found || location.num != 1 || location.method != 0 {
                    return Err(Error::Invalid("legacy AVIF item extent"));
                }
                let mut budget = sample.len();
                let data = location.load(self.file, self.meta, &mut budget)?;
                if !std::ptr::eq(data.as_ref(), sample) {
                    return Err(Error::Invalid("legacy AVIF sample location"));
                }
                found = true;
            }
            Ok(())
        })?;
        if !found {
            return Err(Error::Missing("legacy AVIF item extent"));
        }
        PrimaryItem::from_properties(self.meta, id, info.kind, None)
    }

    // Older AVIF writers omitted ispe on the single attached alpha.
    // Only inherit a direct coded master's dimensions. The AV1 decoder
    // must still validate the decoded monochrome picture against them.
    fn legacy_av1_alpha(&self, id: u32) -> Result<PrimaryItem<'a>> {
        let master = self.image(self.primary_id)?;
        let mut links = self
            .references()
            .filter(|r| r.from == id && &r.kind == b"auxl");
        if &master.kind != b"av01"
            || links.next().is_none_or(|r| r.to != master.id)
            || links.next().is_some()
            || self.alpha_image_id(master.id)? != Some(id)
        {
            return Err(Error::Missing("primary dimensions"));
        }
        let base = PrimaryItem::from_properties(self.meta, master.id, master.kind, None)?;
        let mut item = PrimaryItem::read_properties(self.meta, id, *b"av01", None)?;
        if !matches!(item.av1_config, Some([0x81, _, layout, _, ..]) if layout & 0x10 != 0) {
            return Err(Error::Missing("primary dimensions"));
        }
        item.width = base.width;
        item.height = base.height;
        item.data = super::item_data(self.file, self.meta, id as usize, super::MAX_ITEM_BYTES)?;
        Ok(item)
    }

    fn image(&self, id: u32) -> Result<&ItemInfo> {
        let item = self.item(id).ok_or(Error::Missing("image item"))?;
        if !item.is_image || item.protected {
            return Err(Error::Unsupported("non-image or protected item"));
        }
        Ok(item)
    }
}
