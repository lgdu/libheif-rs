// SPDX-License-Identifier: LGPL-3.0-or-later
mod import;
mod pyramid;
mod tiled;
mod transforms;
pub use tiled::{
    mux_tiled, mux_tiled_alpha_with_properties, mux_tiled_volume, mux_tiled_with_alpha,
    mux_tiled_with_properties,
};
pub use transforms::{mux_calibrated_image, mux_image_with_transforms};

use super::{ItemTable, StillEdits};
use std::collections::HashMap;

use super::{
    AV1_ALPHA, BoxView, Fields, HEVC_ALPHA, Image, Invalid, Layout, Limit, Reference, Relation,
    Result, Source, atom, mux_pair, write_images,
};
use crate::item::{MAX_ITEMS, MAX_PROPERTIES};

// Version 0 item IDs fit u16. The high bit of each narrow ipma entry is
// reserved for the essential flag, leaving seven bits for the property ID.
const _: () = assert!(MAX_ITEMS <= u16::MAX as usize && MAX_PROPERTIES <= 127);

/// Combine 1 to 1000 independently encoded opaque images into one
/// image collection without decoding or re-encoding the packets.
///
/// Item IDs start at 1 in input order. The selected primary image supplies
/// the file brands. Use this crate's canonical single-image files, either
/// RGB8 as in [`super::mux_collection`] or full-range 1/13/6 planar images with
/// monochrome, 4:2:0, 4:2:2 or 4:4:4 sampling at 8, 10 or 12 bits.
/// Inputs must have the same codec. Sampling, bit depth, colour profile,
/// dimensions, clean apertures and compressed data may differ.
/// A single input is validated and returned byte-for-byte.
///
/// The output must fit in 256 MiB and contain at most 100 distinct image
/// properties, shared across all items by type and complete payload.
pub fn mux_images(files: &[&[u8]], primary_id: u32) -> Result<Vec<u8>> {
    check_inputs(files, primary_id)?;
    let first = Source::parse(files[0])?;
    if files.len() == 1 {
        let mut out = Vec::new();
        out.try_reserve_exact(files[0].len()).map_err(|_| Limit)?;
        out.extend_from_slice(files[0]);
        return Ok(out);
    }
    // Preserve the stack-only metadata path for a homogeneous RGB8 pair.
    // For larger collections keep only the remapped associations and packet
    // slices. A one-shot mux doesn't need an editable copy of each layout.
    let second = Source::parse(files[1])?;
    if files.len() == 2
        && !first.layout.planar
        && !second.layout.planar
        && first.layout.chroma == second.layout.chroma
    {
        return mux_pair(first, second, Relation::Collection(primary_id as u16));
    }
    let kind = first.kind;
    let mut ftyp = first.layout.ftyp;
    let mut props = Properties::default();
    let mut images = Vec::new();
    images.try_reserve_exact(files.len()).map_err(|_| Limit)?;
    let sources = [Ok(first), Ok(second)]
        .into_iter()
        .chain(files[2..].iter().map(|file| Source::parse(file)));
    for (id, source) in (1..).zip(sources) {
        let source = source?;
        if source.kind != kind {
            return Err(Invalid("image collection codec"));
        }
        if id == primary_id {
            ftyp = source.layout.ftyp;
        }
        images.push(props.add::<6>(&source.into(), kind == *b"av01")?);
    }
    props.finish(ftyp, &kind, primary_id as u16, &[], &images)
}

fn check_inputs(files: &[&[u8]], primary_id: u32) -> Result<()> {
    if files.len() > MAX_ITEMS {
        return Err(Limit);
    }
    if primary_id == 0 || primary_id > files.len() as u32 {
        return Err(Invalid("primary image id"));
    }
    Ok(())
}

const AV1_DEPTH: &[u8] = b"\0\0\0\0urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0";
const HEVC_DEPTH: &[u8] = b"\0\0\0\0urn:mpeg:hevc:2015:auxid:2\0";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Independent,
    Thumbnail(u16),
    Alpha(u16, bool),
    Depth(u16),
}

impl Role {
    fn master(self) -> Option<u16> {
        match self {
            Self::Independent => None,
            Self::Thumbnail(id) | Self::Alpha(id, _) | Self::Depth(id) => Some(id),
        }
    }

    fn auxiliary(self, av1: bool) -> Option<&'static [u8]> {
        match self {
            Self::Alpha(..) => Some(if av1 { AV1_ALPHA } else { HEVC_ALPHA }),
            Self::Depth(_) => Some(if av1 { AV1_DEPTH } else { HEVC_DEPTH }),
            _ => None,
        }
    }
}

struct Entry<'a> {
    packet: &'a [u8],
    fields: Fields<'a>,
    layout: Layout,
    role: Role,
    extras: Vec<BoxView<'a>>,
    depth_aux: Option<std::borrow::Cow<'a, [u8]>>,
    camera: Option<Vec<u8>>,
    pose: Option<Vec<u8>>,
}

impl<'a> From<Source<'a>> for Entry<'a> {
    fn from(source: Source<'a>) -> Self {
        Self {
            packet: source.packet,
            fields: source.fields,
            layout: source.layout,
            role: Role::Independent,
            extras: Vec::new(),
            depth_aux: None,
            camera: None,
            pose: None,
        }
    }
}

/// An editable, single-codec collection of borrowed compressed images.
///
/// IDs are stable, starting at 1. Each secondary image has one top-level
/// master and one role. Assigning a role replaces its previous assignment.
/// An invalid edit leaves the previous state unchanged. The editor does
/// not decode, resample or premultiply the input pixels.
pub struct ImageCollection<'a> {
    kind: [u8; 4],
    primary: u16,
    entries: Vec<Entry<'a>>,
}

impl<'a> ImageCollection<'a> {
    /// Start from canonical independent images accepted by [`mux_images`].
    /// Limits on the combined property table and file size apply at write time.
    pub fn new(files: &[&'a [u8]], primary_id: u32) -> Result<Self> {
        let set = Self::for_encoding(files, primary_id)?;
        if set
            .entries
            .iter()
            .any(|i| i.layout.av1 != set.entries[0].layout.av1)
        {
            return Err(Invalid("image collection codec"));
        }
        Ok(set)
    }

    /// The C API may select different encoders for each independent packet.
    /// Preserve the homogeneous contract for new(), append() and reopening.
    #[doc(hidden)]
    pub fn for_encoding(files: &[&'a [u8]], primary_id: u32) -> Result<Self> {
        check_inputs(files, primary_id)?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(files.len()).map_err(|_| Limit)?;
        for file in files {
            entries.push(Entry::from(Source::parse(file)?));
        }
        let kind = if entries[primary_id as usize - 1].layout.av1 {
            *b"av01"
        } else {
            *b"hvc1"
        };
        Ok(Self {
            entries,
            kind,
            primary: primary_id as u16,
        })
    }

    /// Replace colour, display, projection and timestamp properties of an encoder-produced item.
    /// Transformations follow the codec's clean aperture, including for alpha.
    #[doc(hidden)]
    pub fn set_still_properties(
        &mut self,
        id: u32,
        properties: impl IntoIterator<Item = ([u8; 4], &'a [u8])>,
    ) -> Result<()> {
        let index = self.index(id)?;
        let mut extras = Vec::new();
        for (kind, payload) in properties {
            if !matches!(
                &kind,
                b"colr"
                    | b"pasp"
                    | b"clli"
                    | b"mdcv"
                    | b"amve"
                    | b"ndwt"
                    | b"irot"
                    | b"imir"
                    | b"prfr"
                    | b"itai"
                    | b"cmin"
                    | b"cmex"
                    | b"cmpd"
                    | b"splz"
                    | b"sbpm"
                    | b"snuc"
            ) && !crate::capture::camera_property(BoxView {
                kind,
                payload,
                payload_offset: 0,
            }) {
                return Err(Invalid("still image property"));
            }
            if extras.len() >= MAX_PROPERTIES {
                return Err(Limit);
            }
            extras.try_reserve(1).map_err(|_| Limit)?;
            extras.push(BoxView {
                kind,
                payload,
                payload_offset: 0,
            });
        }
        let entry = &mut self.entries[index];
        entry.fields.colr = None;
        entry.extras = extras;
        Ok(())
    }

    fn independent(&self, file: &'a [u8]) -> Result<Entry<'a>> {
        let source = Source::parse(file)?;
        if source.kind != self.kind {
            return Err(Invalid("image collection codec"));
        }
        Ok(source.into())
    }

    /// Append a canonical independent image and return its new top-level ID.
    pub fn append(&mut self, file: &'a [u8]) -> Result<u32> {
        if self.entries.len() == MAX_ITEMS {
            return Err(Limit);
        }
        let entry = self.independent(file)?;
        self.entries.try_reserve(1).map_err(|_| Limit)?;
        self.entries.push(entry);
        Ok(self.entries.len() as u32)
    }

    /// Replace an image and all of its properties with a canonical single
    /// image. Its ID, primary status and links are retained. Reject changes
    /// that would invalidate any of the image's roles or attached children.
    pub fn replace(&mut self, id: u32, file: &'a [u8]) -> Result<()> {
        let i = self.index(id)?;
        let mut entry = self.independent(file)?;
        entry.role = self.entries[i].role;
        if let Some(master) = entry.role.master() {
            Self::check_layout(entry.role, &entry, &self.entries[master as usize - 1])?;
        }
        for child in &self.entries {
            if child.role.master() == Some(id as u16) {
                Self::check_layout(child.role, child, &entry)?;
            }
        }
        self.entries[i] = entry;
        Ok(())
    }

    fn index(&self, id: u32) -> Result<usize> {
        if id == 0 || id > self.entries.len() as u32 {
            return Err(Invalid("collection image id"));
        }
        Ok(id as usize - 1)
    }

    /// Choose a top-level image. The writer updates both pitm and ftyp.
    pub fn set_primary(&mut self, id: u32) -> Result<()> {
        if self.entries[self.index(id)?].role != Role::Independent {
            return Err(Invalid("secondary primary image"));
        }
        self.primary = id as u16;
        Ok(())
    }

    /// Make a secondary image independent again. A detached mask regains
    /// the full-range 1/13/6 colour profile of a standalone monochrome input.
    pub fn detach(&mut self, child_id: u32) -> Result<()> {
        let child = self.index(child_id)?;
        self.entries[child].depth_aux = None;
        self.entries[child].role = Role::Independent;
        Ok(())
    }

    /// Both visible dimensions of the thumbnail must be strictly smaller.
    pub fn set_thumbnail(&mut self, child_id: u32, master_id: u32) -> Result<()> {
        self.assign(child_id, master_id, Role::Thumbnail)
    }

    /// Attach one monochrome opacity plane with matching geometry.
    /// Its sample depth is independent of the master.
    /// Set `premultiplied` only for already premultiplied colour samples.
    pub fn set_alpha(&mut self, child_id: u32, master_id: u32, premultiplied: bool) -> Result<()> {
        self.assign(child_id, master_id, |id| Role::Alpha(id, premultiplied))
    }

    /// Attach one monochrome depth plane. Its size and bit depth can differ
    /// from the master. Use [Self::set_depth_representation] to calibrate it.
    pub fn set_depth(&mut self, child_id: u32, master_id: u32) -> Result<()> {
        self.assign(child_id, master_id, Role::Depth)
    }

    /// Set or remove an auxiliary item's depth SEI. Only valid for an
    /// already assigned depth child. Detaching or replacing it clears the SEI.
    pub fn set_depth_representation(
        &mut self,
        child_id: u32,
        info: Option<&crate::DepthRepresentation>,
    ) -> Result<()> {
        let i = self.index(child_id)?;
        let entry = &mut self.entries[i];
        if !matches!(entry.role, Role::Depth(_)) {
            return Err(Invalid("not a depth image"));
        }
        entry.depth_aux = if let Some(info) = info {
            let mut aux = entry.role.auxiliary(entry.layout.av1).unwrap().to_vec();
            aux.extend_from_slice(&info.to_aux_subtype()?);
            Some(aux.into())
        } else {
            None
        };
        Ok(())
    }

    /// Set the item's own camera intrinsics in the original coordinate system.
    pub fn set_camera_intrinsics(
        &mut self,
        id: u32,
        camera: Option<&crate::CameraIntrinsics>,
    ) -> Result<()> {
        let i = self.index(id)?;
        let data = camera.map(crate::CameraIntrinsics::to_cmin).transpose()?;
        let entry = &mut self.entries[i];
        entry
            .extras
            .retain(|p| crate::depth::calibration_payload(*p, *b"cmin").is_none());
        entry.camera = data;
        Ok(())
    }

    /// Replace or remove the item's camera pose in its original world frame.
    pub fn set_camera_extrinsics(
        &mut self,
        id: u32,
        pose: Option<&crate::CameraExtrinsics>,
    ) -> Result<()> {
        let i = self.index(id)?;
        let data = pose.map(crate::CameraExtrinsics::to_cmex).transpose()?;
        let entry = &mut self.entries[i];
        entry
            .extras
            .retain(|p| crate::depth::calibration_payload(*p, *b"cmex").is_none());
        entry.pose = data;
        Ok(())
    }

    fn assign(
        &mut self,
        child_id: u32,
        master_id: u32,
        role: impl FnOnce(u16) -> Role,
    ) -> Result<()> {
        let child = self.index(child_id)?;
        let master = &self.entries[self.index(master_id)?];
        let image = &self.entries[child];
        if child_id == master_id
            || child_id == self.primary as u32
            || master.role != Role::Independent
        {
            return Err(Invalid("image relationship"));
        }
        let role = role(master_id as u16);
        for (i, other) in self.entries.iter().enumerate() {
            if i == child {
                continue;
            }
            if other.role.master() == Some(child_id as u16) {
                return Err(Invalid("nested image relationship"));
            }
            if other.role.master() == Some(master_id as u16)
                && matches!(
                    (role, other.role),
                    (Role::Alpha(..), Role::Alpha(..)) | (Role::Depth(_), Role::Depth(_))
                )
            {
                return Err(Invalid("duplicate auxiliary role"));
            }
        }
        Self::check_layout(role, image, master)?;
        if self.entries[child].role != role {
            self.entries[child].depth_aux = None;
        }
        self.entries[child].role = role;
        Ok(())
    }

    fn check_layout(role: Role, image: &Entry<'_>, master: &Entry<'_>) -> Result<()> {
        match role {
            Role::Thumbnail(_)
                if image.layout.visible.0 >= master.layout.visible.0
                    || image.layout.visible.1 >= master.layout.visible.1 =>
            {
                return Err(Invalid("thumbnail dimensions"));
            }
            Role::Alpha(..)
                if image.layout.chroma != 0
                    || image.fields.ispe != master.fields.ispe
                    || image.fields.clap != master.fields.clap =>
            {
                return Err(Invalid("alpha pair layout"));
            }
            Role::Depth(_) if image.layout.chroma != 0 => {
                return Err(Invalid("depth plane layout"));
            }
            _ => {}
        }
        Ok(())
    }

    /// Serialize a snapshot, preserving ID and packet order. References are
    /// emitted in child ID order, with prem immediately after its auxl.
    /// At most 1000 reference records, 100 distinct properties and 256 MiB.
    pub fn write(&self) -> Result<Vec<u8>> {
        if self
            .entries
            .iter()
            .all(|i| i.extras.is_empty() && i.camera.is_none() && i.pose.is_none())
        {
            self.serialize::<6>(&StillEdits::default())
        } else {
            self.write_with_items(&StillEdits::default())
        }
    }

    #[doc(hidden)]
    pub fn write_with_items(&self, edits: &StillEdits) -> Result<Vec<u8>> {
        self.serialize::<256>(edits)
    }

    fn serialize<const N: usize>(&self, edits: &StillEdits) -> Result<Vec<u8>> {
        let ftyp = self.entries[self.primary as usize - 1].layout.ftyp;
        let mut properties = Properties {
            limit: edits.property_limit,
            ..Default::default()
        };
        let count = self.entries.len() + edits.metadata_count() + edits.reserved_tracks();
        edits.check(count, &[])?;
        let mut images = Vec::<Image<'_, N>>::with_capacity(count);
        let mut refs = Vec::new();
        let mut slots = Vec::with_capacity(self.entries.len() + 1);
        slots.push(0);
        let mut entries = self.entries.iter();
        // Extra C API properties use libheif's raw box class. Even a
        // raw clap is descriptive during the ipma stable partition and
        // precedes typed orientation properties supplied at encode time.
        let mut typed_transforms = vec![
            0u8;
            if edits.properties.is_empty() {
                0
            } else {
                count
            }
        ];
        let mut extras = edits.properties.iter().peekable();
        for id in 1..=count as u16 {
            if edits.tracks.contains(&id) {
                // Keep references, delayed property edits and codec slots keyed
                // by the public ID. write_images omits these empty slots.
                images.push(Image {
                    kind: [0; 4],
                    packet: &[],
                    associations: [0; N],
                });
            } else if let Some(meta) = edits.items.get(&id) {
                images.push(Image {
                    kind: meta.kind,
                    packet: &meta.data,
                    associations: [0; N],
                });
            } else {
                // Automatic alpha uses a codec slot. Insert it at the file ID
                // assigned by the caller even when metadata precedes the image.
                let image = entries.next().ok_or(Invalid("metadata id"))?;
                let slot = slots.len() as u16;
                slots.push(id);
                if let Some(master) = image.role.master() {
                    let thumb = matches!(image.role, Role::Thumbnail(_));
                    refs.push((if thumb { *b"thmb" } else { *b"auxl" }, slot, master));
                    if matches!(image.role, Role::Alpha(_, true)) {
                        refs.push((*b"prem", master, slot));
                    }
                }
                images.push(properties.add_calibrated::<N>(
                    image,
                    image.layout.av1,
                    image.depth_aux.as_deref(),
                    image.camera.as_deref(),
                    image.pose.as_deref(),
                )?);
            }
            if !typed_transforms.is_empty() {
                let a = &images[id as usize - 1].associations;
                let n = a[0] as usize;
                typed_transforms[id as usize - 1] = a[1..=n]
                    .iter()
                    .rev()
                    .take_while(|&&v| {
                        transform(&properties.ordered[usize::from(v & 0x7fff) - 1].kind)
                    })
                    .count() as u8;
            }
            while let Some(prop) = extras.next_if(|p| p.through == id) {
                let a = &mut images[prop.id as usize - 1].associations;
                let code = properties.index(prop.kind, &prop.payload)?;
                let n = a[0] as usize;
                if n + 1 >= N {
                    return Err(Limit);
                }
                if a[1..=n].iter().any(|v| v & 0x7fff == code) {
                    return Err(Invalid("duplicate association"));
                }
                let typed = usize::from(typed_transforms[prop.id as usize - 1]);
                let pos = if typed != 0 || transform(&prop.kind) {
                    n - typed
                } else {
                    a[1..=n]
                        .iter()
                        .position(|v| {
                            transform(&properties.ordered[usize::from(v & 0x7fff) - 1].kind)
                        })
                        .unwrap_or(n)
                };
                a.copy_within(pos + 1..n + 1, pos + 2);
                a[pos + 1] = code | if prop.essential { 0x8000 } else { 0 };
                a[0] += 1;
            }
        }
        if extras.next().is_some() {
            return Err(Invalid("property insertion order"));
        }
        let primary = edits.primary.unwrap_or(slots[self.primary as usize]);
        for (_, from, to) in &mut refs {
            *from = slots[*from as usize];
            *to = slots[*to as usize];
        }
        let data = properties.write_table(
            ftyp,
            ItemTable {
                kind: &self.kind,
                primary,
                refs: &refs,
                edits,
            },
            &images,
        )?;
        if let Some((_, base, _)) = edits.tone {
            let index = crate::ImageIndex::parse(&data)?;
            if primary != base {
                return Err(Invalid("tone map base must be primary"));
            }
            if index.has_derived_gain() {
                index
                    .derived_iso_gain_map()?
                    .ok_or(Invalid("missing derived gain"))?;
            } else {
                index.iso_gain_map()?.ok_or(Invalid("missing gain"))?;
            }
        }
        Ok(data)
    }
}

fn transform(kind: &[u8; 4]) -> bool {
    matches!(kind, b"clap" | b"irot" | b"imir")
}

// A hash lookup avoids repeatedly comparing long HEVC parameter sets.
// Keep a separate list in first-seen order for deterministic ipco output.
#[derive(Default)]
pub(super) struct Properties<'a> {
    ordered: Vec<BoxView<'a>>,
    indices: HashMap<([u8; 4], &'a [u8]), u16>,
    limit: Option<usize>,
}

impl<'a> Properties<'a> {
    fn intern(&mut self, property: BoxView<'a>) -> Result<u16> {
        let key = property.key();
        if let Some(&id) = self.indices.get(&key) {
            return Ok(id);
        }
        if self.ordered.len() >= self.limit.unwrap_or(MAX_PROPERTIES) {
            return Err(Limit);
        }
        self.ordered.try_reserve(1).map_err(|_| Limit)?;
        self.indices.try_reserve(1).map_err(|_| Limit)?;
        self.ordered.push(property);
        let id = self.ordered.len() as u16;
        self.indices.insert(key, id);
        Ok(id)
    }

    pub(super) fn ordered(&self) -> &[BoxView<'a>] {
        &self.ordered
    }

    pub(super) fn field(&mut self, kind: [u8; 4], payload: &'a [u8]) -> Result<u8> {
        self.index(kind, payload)
            .and_then(|id| if id <= 127 { Ok(id as u8) } else { Err(Limit) })
    }
    fn index(&mut self, kind: [u8; 4], payload: &'a [u8]) -> Result<u16> {
        self.intern(BoxView {
            kind,
            payload,
            payload_offset: 0,
        })
    }

    fn finish<const N: usize>(
        self,
        ftyp: &[u8],
        kind: &[u8; 4],
        primary: u16,
        refs: &[Reference],
        images: &[Image<'_, N>],
    ) -> Result<Vec<u8>> {
        self.write_table(
            ftyp,
            ItemTable {
                kind,
                primary,
                refs,
                edits: &StillEdits::default(),
            },
            images,
        )
    }

    fn write_table<const N: usize>(
        self,
        ftyp: &[u8],
        table: ItemTable<'_>,
        images: &[Image<'_, N>],
    ) -> Result<Vec<u8>> {
        let size = self.ordered.iter().map(|p| 8 + p.payload.len()).sum();
        write_images(ftyp, table, images, size, |out| {
            for p in self.ordered {
                atom(out, &p.kind, |out| out.extend_from_slice(p.payload));
            }
        })
    }

    fn add<const N: usize>(&mut self, entry: &Entry<'a>, av1: bool) -> Result<Image<'a, N>> {
        self.add_calibrated(entry, av1, None, None, None)
    }

    fn add_calibrated<const N: usize>(
        &mut self,
        entry: &Entry<'a>,
        av1: bool,
        depth_aux: Option<&'a [u8]>,
        camera: Option<&'a [u8]>,
        pose: Option<&'a [u8]>,
    ) -> Result<Image<'a, N>> {
        let fields = &entry.fields;
        let aux = depth_aux.or_else(|| entry.role.auxiliary(av1));
        let mut associations = [0; N];
        let mut n = 0;
        let mut push = |value| -> Result<()> {
            n += 1;
            *associations.get_mut(n).ok_or(Limit)? = value;
            Ok(())
        };
        push(0x8000 | self.index(if av1 { *b"av1C" } else { *b"hvcC" }, fields.config)?)?;
        if let Some(colr) = fields.colr.filter(|_| aux.is_none()) {
            push(self.index(*b"colr", colr)?)?;
        }
        // Match libheif's association and interning order even when both
        // ICC and NCLX are present. Alpha does not carry colour boxes.
        if aux.is_none() {
            for &prop in entry.extras.iter().filter(|p| &p.kind == b"colr") {
                push(self.intern(prop)?)?;
            }
        }
        push(self.index(*b"ispe", fields.ispe)?)?;
        // The clean aperture precedes pixi in ipco but is associated last.
        let clap = fields.clap.map(|v| self.index(*b"clap", v)).transpose()?;
        push(self.index(*b"pixi", fields.pixi)?)?;
        let transform = |p: &&BoxView<'_>| matches!(&p.kind, b"irot" | b"imir");
        for &prop in entry
            .extras
            .iter()
            .filter(|p| &p.kind != b"colr" && !transform(p))
        {
            push(self.intern(prop)?)?;
        }
        if let Some(camera) = camera {
            push(self.index(*b"cmin", camera)?)?;
        }
        if let Some(pose) = pose {
            push(self.index(*b"cmex", pose)?)?;
        }
        if let Some(aux) = aux {
            push(0x8000 | self.index(*b"auxC", aux)?)?;
        }
        if let Some(clap) = clap {
            push(0x8000 | clap)?;
        }
        for &prop in entry.extras.iter().filter(transform) {
            push(0x8000 | self.intern(prop)?)?;
        }
        associations[0] = n as u16;
        Ok(Image {
            kind: if av1 { *b"av01" } else { *b"hvc1" },
            packet: entry.packet,
            associations,
        })
    }
}

// Uncompressed tiles have no av1C/hvcC. The generic item directory and
// property interning are shared with compressed grids, including idat offsets.
impl StillEdits {
    #[doc(hidden)]
    pub fn write_uncompressed_grid(&self, primary: u32) -> Result<Vec<u8>> {
        if !self.is_canvas(primary)
            || self.metadata_kind(primary) != Some(*b"grid")
            || self
                .items
                .values()
                .any(|v| !matches!(&v.kind, b"grid" | b"unci"))
        {
            return Err(Invalid("uncompressed grid"));
        }
        self.write_rasters(primary, b"unci", b"mif1\0\0\0\0mif1iso8")
    }

    #[doc(hidden)]
    pub fn write_masks(&self, primary: u32) -> Result<Vec<u8>> {
        if !self.is_canvas(primary) || !self.items.values().any(|i| &i.kind == b"mski") {
            return Err(Invalid("missing mask image"));
        }
        self.write_rasters(primary, b"mski", b"mif1\0\0\0\0mif1miaf")
    }

    pub(crate) fn write_uncompressed_alpha(mut self, premultiplied: bool) -> Result<Vec<u8>> {
        self.property(2, 2, *b"auxC", AV1_ALPHA.to_vec(), true)?;
        self.reference(2, *b"auxl", 2, &[1])?;
        self.hidden.insert(2);
        if premultiplied {
            self.reference(2, *b"prem", 1, &[2])?;
        }
        self.write_rasters(1, b"unci", b"mif1\0\0\0\0mif1iso8")
    }

    fn write_rasters(&self, primary: u32, kind: &[u8; 4], brands: &[u8]) -> Result<Vec<u8>> {
        self.check(self.items.len(), &[])?;
        let mut props = Properties::default();
        let mut images = Vec::with_capacity(self.items.len());
        for (&id, item) in &self.items {
            if id as usize != images.len() + 1 {
                return Err(Invalid("uncompressed grid id"));
            }
            let mut associations = [0; 16];
            for p in self.properties.iter().filter(|p| p.id == id) {
                let code = props.index(p.kind, &p.payload)?;
                associations[0] += 1;
                let i = associations[0] as usize;
                *associations.get_mut(i).ok_or(Limit)? =
                    code | if p.essential { 0x8000 } else { 0 };
            }
            images.push(Image {
                kind: item.kind,
                packet: &item.data,
                associations,
            });
        }
        props.write_table(
            self.brands(brands),
            ItemTable {
                kind,
                primary: primary as u16,
                refs: &[],
                edits: self,
            },
            &images,
        )
    }
}

#[cfg(test)]
mod upstream_properties {
    use super::*;
    fn ispe(h: u32) -> Vec<u8> {
        [0, 100, h].into_iter().flat_map(u32::to_be_bytes).collect()
    }

    #[test]
    fn box_equals() {
        let a = ispe(200);
        let b = ispe(250);
        let c = ispe(200);
        let props = [
            BoxView {
                kind: *b"ispe",
                payload: &a,
                payload_offset: 8,
            },
            BoxView {
                kind: *b"ispe",
                payload: &b,
                payload_offset: 28,
            },
            BoxView {
                kind: *b"ispe",
                payload: &c,
                payload_offset: 48,
            },
            BoxView {
                kind: *b"clap",
                payload: &[0; 32],
                payload_offset: 68,
            },
        ];
        let equal =
            |a: usize, b: usize| props.get(a).map(BoxView::key) == props.get(b).map(BoxView::key);
        assert!(!equal(0, 1) && equal(0, 2) && equal(2, 0));
        assert!(!equal(0, 4) && !equal(3, 0) && !equal(4, 0));
    }

    #[test]
    fn box_intern_once() {
        let rows = [ispe(200), ispe(250), ispe(200)];
        let mut table = Properties::default();
        let ids = rows
            .each_ref()
            .map(|p| table.field(*b"ispe", p).unwrap() - 1);
        assert_eq!(ids, [0, 1, 0]);
        assert_eq!(table.ordered().len(), 2);
    }
}
