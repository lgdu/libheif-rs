// SPDX-License-Identifier: LGPL-3.0-or-later
//! All edits are staged on the current collection, including when the owner
//! handle came from an earlier snapshot. Only a complete parse commits a change.
use super::{
    Collection, Context, Encoder, EncodingOptions, Error, Failure, Handle, INVALID, Image, NULL,
    Ordering, encode, error, guarded,
};
use crate::metadata::{ClockInfo, Timestamp, UserDescription};
use heif_core::{ImageIndex, RegionWriter};
use std::{
    ffi::{CStr, c_char, c_void},
    mem::MaybeUninit,
    ptr,
};

#[cfg(all(feature = "header-exports", feature = "experimental-images"))]
mod camera;

type Slot<'a> = Option<&'a mut MaybeUninit<u32>>;
fn report(out: Slot<'_>, value: u32) {
    if let Some(slot) = out {
        slot.write(value);
    }
}

impl Collection {
    fn commit(self, ctx: &mut Context) -> Result<(), Error> {
        if self.items.is_empty() && self.primary.load(Ordering::Relaxed) == 0 {
            return ctx.stage_items(self);
        }
        let primary = self.primary.load(Ordering::Relaxed);
        self.publish(ctx, primary, primary)?;
        Ok(())
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_encode_thumbnail(
    ctx: *mut Context,
    image: *const Image,
    owner: Option<&Handle>,
    encoder: *mut Encoder,
    options: *const EncodingOptions,
    bbox: i32,
    out: *mut *mut Handle,
) -> Error {
    if owner.is_none() {
        if !out.is_null() {
            // SAFETY: optional caller-supplied handle slot.
            unsafe { out.write(ptr::null_mut()) };
        }
        return NULL;
    }
    // SAFETY: all inputs remain live for the duration of the synchronous encode.
    unsafe { encode(ctx, image, encoder, options, out, owner.map(|h| (h, bbox))) }
}

fn references(ctx: &mut Context, kind: [u8; 4], from: u32, targets: &[u32]) -> Result<(), Error> {
    if targets.is_empty() || targets.contains(&from) {
        return Err(INVALID);
    }
    ctx.prepare_import()?;
    let index = ImageIndex::parse(ctx.bytes()).map_err(Failure::from)?;
    let child = index.item(from).ok_or(Failure::NoItem)?;
    let relation = matches!(&kind, b"thmb" | b"auxl");
    if relation {
        let same_role = match &kind {
            b"thmb" => child.is_thumbnail && !child.is_auxiliary,
            b"auxl" => child.is_auxiliary && !child.is_thumbnail,
            _ => false,
        };
        if (!child.is_top_level() && !same_role)
            || child.is_mask
            || from == index.primary_id()
            || targets.len() > 1000
        {
            return Err(INVALID);
        }
        // A child may have multiple masters, including across consecutive
        // calls. Reject the entire batch if any edge is a duplicate.
        let mut owners = std::collections::BTreeSet::new();
        for r in index
            .references()
            .filter(|r| r.from == from && r.kind == kind)
        {
            owners.insert(r.to);
        }
        if targets.iter().any(|&id| !owners.insert(id)) {
            return Err(INVALID);
        }
    }
    for &to in targets {
        let parent = index.item(to).ok_or(Failure::NoItem)?;
        if relation && (!parent.is_image || parent.is_thumbnail || parent.is_auxiliary) {
            return Err(INVALID);
        }
    }
    let check_auxiliaries = |data: &[u8]| -> Result<(), Error> {
        let after = ImageIndex::parse(data).map_err(Failure::from)?;
        after.auxiliary_type(from).map_err(Failure::from)?;
        for &id in targets {
            // Validate depth, alpha and prem pairing for every owner,
            // including owners other than the current primary.
            after.other_auxiliary_images(id).map_err(Failure::from)?;
        }
        Ok(())
    };
    if ctx.imported_still() {
        // Keep the existing derived graph, alpha pairing and mask indices
        // immutable. Only attach independent pictures or descriptive items.
        if matches!(&kind, b"dimg" | b"prem" | b"mask" | b"text")
            || relation
                && index
                    .references()
                    .any(|r| r.to == from && matches!(&r.kind, b"thmb" | b"auxl"))
        {
            return Err(INVALID);
        }
        let data = RegionWriter::preserving_media(ctx.bytes(), ctx.limits.input_limit())
            .and_then(|w| w.write_with_reference(kind, from, targets))
            .map_err(Failure::from)?;
        if &kind == b"auxl" {
            check_auxiliaries(&data)?;
        }
        return ctx.replace_still(data);
    }
    let mut c = ctx.collection()?;
    if relation
        && index.references().any(|r| {
            r.to == from
                && matches!(&r.kind, b"thmb" | b"auxl")
                && !c.items.iter().any(|i| i.id == r.from && i.alpha.is_some())
        })
    {
        return Err(INVALID);
    }
    c.edits
        .reference(c.next_id() - 1, kind, from, targets)
        .map_err(Failure::from)?;
    if &kind == b"auxl" {
        let primary = c.primary.load(Ordering::Relaxed);
        let data = c.serialize(primary)?;
        check_auxiliaries(&data)?;
        ctx.publish(c, data, primary, primary)?;
        return Ok(());
    }
    c.commit(ctx)
}

// The C header's parameter names disagree with the implementation in
// 1.23.7. Its C++ wrapper passes the thumbnail first, just like the ABI.
#[unsafe(no_mangle)]
extern "C" fn heif_context_assign_thumbnail(
    ctx: Option<&mut Context>,
    thumbnail: Option<&Handle>,
    master: Option<&Handle>,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        if ctx.imported_still() {
            let (child, owner) = (thumbnail.ok_or(NULL)?, master.ok_or(NULL)?);
            if !ptr::eq(child.settings(), ctx.settings.as_ref())
                || !ptr::eq(owner.settings(), ctx.settings.as_ref())
            {
                return Err(Failure::NoItem.into());
            }
            return references(ctx, *b"thmb", child.info.id, &[owner.info.id]);
        }
        let c = ctx.collection()?;
        let from = c.check_handle(thumbnail.ok_or(NULL)?)?;
        let to = c.check_handle(master.ok_or(NULL)?)?;
        references(ctx, *b"thmb", from, &[to])
    })
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_add_item_reference(
    ctx: Option<&mut Context>,
    kind: u32,
    from: u32,
    to: u32,
) -> Error {
    guarded(|| references(ctx.ok_or(NULL)?, kind.to_be_bytes(), from, &[to]))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_item_references(
    ctx: Option<&mut Context>,
    kind: u32,
    from: u32,
    to: *const u32,
    count: i32,
) -> Error {
    guarded(|| {
        if !(1..=1000).contains(&count) {
            return Err(INVALID);
        }
        if to.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller provides count contiguous item IDs.
        let ids = unsafe { std::slice::from_raw_parts(to, count as usize) };
        references(ctx.ok_or(NULL)?, kind.to_be_bytes(), from, ids)
    })
}

unsafe fn copy_bytes(ctx: &Context, data: *const u8, len: usize) -> Result<Vec<u8>, Error> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if data.is_null() {
        return Err(NULL);
    }
    if len > ctx.limits.input_limit().min(256 << 20) {
        return Err(Failure::Limit.into());
    }
    // SAFETY: the caller retains a readable, non-null input of len bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    let mut copy = Vec::new();
    copy.try_reserve_exact(len).map_err(|_| Failure::Memory)?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

// All strings are borrowed only while building an edit. Returning owned
// bytes also allows passing a string previously obtained from this context.
unsafe fn string(p: *const c_char) -> Result<Vec<u8>, Error> {
    if p.is_null() {
        return Err(NULL);
    }
    // SAFETY: a non-null string argument points at a NUL-terminated string.
    Ok(unsafe { CStr::from_ptr(p) }.to_bytes().to_vec())
}
unsafe fn fourcc(p: *const c_char) -> Result<[u8; 4], Error> {
    if p.is_null() {
        return Err(INVALID);
    }
    // SAFETY: this is the item_type argument.
    unsafe { string(p) }?.try_into().map_err(|_| INVALID)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_set_item_name(
    ctx: Option<&mut Context>,
    id: u32,
    name: *const c_char,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        if ctx.imported_still() {
            ctx.prepare_import()?;
            let index = ImageIndex::parse(ctx.bytes()).map_err(Failure::from)?;
            if index.item(id).is_none() {
                return Err(error(1, 2000, c"Item does not exist"));
            }
            // SAFETY: the caller provides a terminated item name.
            let name = unsafe { string(name) }?;
            let data = RegionWriter::preserving_media(ctx.bytes(), ctx.limits.input_limit())
                .and_then(|w| w.write_with_name(id, &name))
                .map_err(Failure::from)?;
            return ctx.replace_still(data);
        }
        let mut c = ctx.collection()?;
        if id == 0 || id >= c.next_id() {
            return Err(error(1, 2000, c"Item does not exist"));
        }
        // SAFETY: the caller provides a terminated item name.
        let name = unsafe { string(name) }?;
        c.edits.name(id, &name).map_err(Failure::from)?;
        c.commit(ctx)
    })
}

struct Block<'a> {
    kind: [u8; 4],
    label: &'a [u8],
    encoding: &'a [u8],
    method: u32,
    exif: bool,
}
impl Block<'_> {
    fn new(kind: [u8; 4]) -> Self {
        Self {
            kind,
            label: &[],
            encoding: &[],
            method: 0,
            exif: false,
        }
    }

    unsafe fn add(
        self,
        ctx: &mut Context,
        parent: Option<&Handle>,
        data: *const c_void,
        size: i32,
        out: Slot<'_>,
    ) -> Result<(), Error> {
        let size = usize::try_from(size).map_err(|_| INVALID)?;
        // SAFETY: size was checked before converting the input to bytes.
        let mut payload = unsafe { copy_bytes(ctx, data.cast(), size) }?;
        // Auto selects plain storage. Already compressed MIME items have
        // a supplied encoding name and must never be compressed twice.
        let encoding = if matches!(self.method, 0 | 1) {
            self.encoding
        } else {
            let (codec, name) = crate::metadata::method(self.method).ok_or(error(
                4,
                3005,
                c"Unsupported header compression method",
            ))?;
            payload = codec.pack(&payload).map_err(Failure::from)?;
            name
        };
        if self.exif {
            let offset = payload
                .windows(4)
                .position(|b| matches!(b, b"II*\0" | b"MM\0*"))
                .ok_or(INVALID)?;
            payload.splice(..0, (offset as u32).to_be_bytes());
        }
        match &self.kind {
            b"tmap" => {
                heif_core::IsoGainMapMetadata::parse_tmap(&payload).map_err(Failure::from)?;
            }
            b"iden" if !payload.is_empty() => return Err(INVALID),
            _ => {}
        }
        if ctx.imported_still() {
            if parent.is_some_and(|h| !ptr::eq(h.settings(), ctx.settings.as_ref())) {
                return Err(Failure::NoItem.into());
            }
            // Preserve IDs already assigned to pending captions and regions.
            let cap = ctx.limits.input_limit();
            let input = ctx.metadata_input(cap)?;
            let mut writer = RegionWriter::preserving_media(&input, cap).map_err(Failure::from)?;
            let id = writer
                .add_metadata_block(
                    parent.map_or(0, |h| h.info.id),
                    self.kind,
                    self.label,
                    encoding,
                    payload,
                )
                .map_err(Failure::from)?;
            ctx.replace_still(writer.write().map_err(Failure::from)?)?;
            ctx.settings.notes().last = id;
            report(out, id);
            return Ok(());
        }
        let mut c = ctx.collection()?;
        let id = c.next_id();
        if let Some(handle) = parent {
            let master = c.check_handle(handle)?;
            c.edits
                .reference(id, *b"cdsc", id, &[master])
                .map_err(Failure::from)?;
        }
        c.edits
            .add_metadata(id, self.kind, self.label, encoding, payload)
            .map_err(Failure::from)?;
        c.commit(ctx)?;
        report(out, id);
        Ok(())
    }
}

#[cfg(feature = "imported-writeback")]
#[unsafe(no_mangle)]
extern "C" fn heif_rs_context_remove_metadata(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    block: u32,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        let owner = owner.ok_or(NULL)?;
        if !ctx.imported_still() {
            return Err(crate::UNSUPPORTED);
        }
        if !ctx.current_owner(owner) {
            return Err(Failure::NoItem.into());
        }
        let cap = ctx.limits.input_limit();
        let input = ctx.metadata_input(cap)?;
        let writer = RegionWriter::preserving_media(&input, cap).map_err(Failure::from)?;
        let bytes = writer
            .write_without_metadata_block(owner.info.id, block)
            .map_err(Failure::from)?;
        let last = ImageIndex::parse(&bytes)
            .map_err(Failure::from)?
            .items()
            .last()
            .map_or(0, |i| i.id);
        ctx.replace_still(bytes)?;
        ctx.settings.notes().last = last;
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_exif_metadata(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    data: *const c_void,
    size: i32,
) -> Error {
    guarded(|| {
        let block = Block {
            exif: true,
            ..Block::new(*b"Exif")
        };
        // SAFETY: the data and size are a borrowed Exif payload.
        unsafe { block.add(ctx.ok_or(NULL)?, Some(owner.ok_or(NULL)?), data, size, None) }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_XMP_metadata(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    data: *const c_void,
    size: i32,
) -> Error {
    // SAFETY: forward all arguments, selecting uncompressed storage.
    unsafe { heif_context_add_XMP_metadata2(ctx, owner, data, size, 0) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_XMP_metadata2(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    data: *const c_void,
    size: i32,
    method: u32,
) -> Error {
    guarded(|| {
        let block = Block {
            method,
            label: b"application/rdf+xml",
            ..Block::new(*b"mime")
        };
        // SAFETY: the input is the caller's XMP byte span.
        unsafe { block.add(ctx.ok_or(NULL)?, Some(owner.ok_or(NULL)?), data, size, None) }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_generic_metadata(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    data: *const c_void,
    size: i32,
    kind: *const c_char,
    content: *const c_char,
) -> Error {
    guarded(|| {
        // SAFETY: type and optional content type are terminated strings.
        let kind = unsafe { fourcc(kind) }?;
        let label = if content.is_null() {
            Vec::new()
        } else {
            // SAFETY: non-null optional content type.
            unsafe { string(content) }?
        };
        let block = Block {
            label: &label,
            ..Block::new(kind)
        };
        // SAFETY: the caller retains data for this call.
        unsafe { block.add(ctx.ok_or(NULL)?, Some(owner.ok_or(NULL)?), data, size, None) }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_generic_uri_metadata(
    ctx: Option<&mut Context>,
    owner: Option<&Handle>,
    data: *const c_void,
    size: i32,
    uri: *const c_char,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        // SAFETY: the URI is a terminated string.
        let label = unsafe { string(uri) }?;
        let block = Block {
            label: &label,
            ..Block::new(*b"uri ")
        };
        // SAFETY: the caller retains data for this call.
        unsafe { block.add(ctx.ok_or(NULL)?, Some(owner.ok_or(NULL)?), data, size, out) }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_item(
    ctx: Option<&mut Context>,
    kind: *const c_char,
    data: *const c_void,
    size: i32,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        // SAFETY: type is a terminated string, data spans size bytes.
        unsafe { Block::new(fourcc(kind)?).add(ctx.ok_or(NULL)?, None, data, size, out) }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_uri_item(
    ctx: Option<&mut Context>,
    uri: *const c_char,
    data: *const c_void,
    size: i32,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        // SAFETY: the URI is a terminated string.
        let label = unsafe { string(uri) }?;
        let block = Block {
            label: &label,
            ..Block::new(*b"uri ")
        };
        // SAFETY: the caller retains data for this call.
        unsafe { block.add(ctx.ok_or(NULL)?, None, data, size, out) }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_mime_item(
    ctx: Option<&mut Context>,
    content: *const c_char,
    method: u32,
    data: *const c_void,
    size: i32,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        // SAFETY: the content type is a terminated string.
        let label = unsafe { string(content) }?;
        let block = Block {
            label: &label,
            method,
            ..Block::new(*b"mime")
        };
        // SAFETY: the caller retains data for this call.
        unsafe { block.add(ctx.ok_or(NULL)?, None, data, size, out) }
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_precompressed_mime_item(
    ctx: Option<&mut Context>,
    content: *const c_char,
    encoding: *const c_char,
    data: *const c_void,
    size: i32,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        // SAFETY: both labels are terminated strings.
        let (label, encoding) = unsafe { (string(content)?, string(encoding)?) };
        let block = Block {
            label: &label,
            encoding: &encoding,
            ..Block::new(*b"mime")
        };
        // SAFETY: the caller retains data for this call.
        unsafe { block.add(ctx.ok_or(NULL)?, None, data, size, out) }
    })
}

fn associate(
    ctx: &mut Context,
    id: u32,
    kind: [u8; 4],
    payload: Vec<u8>,
    essential: bool,
    out: Slot<'_>,
) -> Result<(), Error> {
    let single = ctx.authored_unci();
    let imported = cfg!(feature = "imported-writeback") && ctx.imported_still();
    if imported {
        ctx.prepare_import()?;
        if ImageIndex::parse(ctx.bytes())
            .map_err(Failure::from)?
            .item(id)
            .is_none()
        {
            return Err(error(1, 2006, c"Item does not exist"));
        }
    }
    let collection = (single.is_none() && !imported)
        .then(|| ctx.collection())
        .transpose()?;
    if id == 0
        || single.is_some_and(|primary| id != primary)
        || collection.as_ref().is_some_and(|c| id >= c.next_id())
    {
        return Err(error(1, 2006, c"Item does not exist"));
    }
    let props = if let Some(early) = ctx.early_items() {
        early.metadata_kind(id).ok_or(Failure::NoItem)?;
        early.metadata_properties(id)
    } else {
        crate::metadata::properties(ctx.bytes(), id)
    };
    if matches!(&kind, b"elng" | b"taic" | b"itai" | b"auxC")
        && props.iter().any(|p| p.kind == kind)
    {
        return Err(if &kind == b"elng" {
            error(5, 0, c"Duplicate language")
        } else {
            INVALID
        });
    }
    if &kind == b"auxC"
        && (payload.get(..4) != Some(&[0; 4]) || !payload[4..].contains(&0) || payload[4] == 0)
    {
        return Err(INVALID);
    }
    let number = props.len() as u32 + 1;
    let Some(mut c) = collection else {
        let data = (if imported {
            RegionWriter::preserving_media(ctx.bytes(), ctx.limits.input_limit())
        } else {
            RegionWriter::new(ctx.bytes())
        })
        .and_then(|w| w.write_with_property(id, kind, &payload, essential))
        .map_err(Failure::from)?;
        ctx.replace_still(data)?;
        report(out, number);
        return Ok(());
    };
    c.edits
        .property(c.next_id() - 1, id, kind, payload, essential)
        .map_err(Failure::from)?;
    if essential {
        // Retry only an authored unknown essential property. Neither the
        // input parser nor any existing essential bit is relaxed.
        if let Err(err) = c.clone().commit(ctx) {
            if (err.code, err.subcode) != (4, 3007) {
                return Err(err);
            }
            c.essential_at_write
                .push(c.edits.set_last_essential(false).map_err(Failure::from)?);
            c.commit(ctx)?;
        }
    } else {
        c.commit(ctx)?;
    }
    report(out, number);
    Ok(())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_add_raw_property(
    ctx: Option<&mut Context>,
    id: u32,
    kind: u32,
    uuid: *const u8,
    data: *const u8,
    size: usize,
    essential: i32,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        if data.is_null() {
            return Err(NULL);
        }
        let kind = kind.to_be_bytes();
        // SAFETY: the supplied property bytes are readable for size bytes.
        let mut bytes = unsafe { copy_bytes(ctx, data, size) }?;
        if &kind == b"uuid" {
            // SAFETY: uuid denotes a 16-byte extended type.
            let prefix = unsafe { copy_bytes(ctx, uuid, 16) }?;
            bytes.splice(..0, prefix);
        }
        associate(ctx, id, kind, bytes, essential != 0, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_add_property_user_description(
    ctx: Option<&mut Context>,
    id: u32,
    description: Option<&UserDescription>,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        let d = description.ok_or(NULL)?;
        let mut bytes = vec![0; 4];
        for p in [d.lang, d.name, d.description, d.tags] {
            if !p.is_null() {
                // SAFETY: each non-null optional field is a C string.
                bytes.extend(unsafe { string(p) }?);
            }
            bytes.push(0);
        }
        associate(ctx.ok_or(NULL)?, id, *b"udes", bytes, false, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_item_set_property_extended_language(
    ctx: Option<&mut Context>,
    id: u32,
    language: *const c_char,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        let mut bytes = vec![0; 4];
        // SAFETY: the caller provides the terminated language tag.
        bytes.extend(unsafe { string(language) }?);
        bytes.push(0);
        associate(ctx.ok_or(NULL)?, id, *b"elng", bytes, false, out)
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_item_set_property_tai_clock_info(
    ctx: Option<&mut Context>,
    id: u32,
    info: Option<&ClockInfo>,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        let value = info.ok_or(NULL)?;
        if value.clock_type > 3 {
            return Err(INVALID);
        }
        let mut bytes = vec![0; 4];
        bytes.extend(value.time_uncertainty.to_be_bytes());
        bytes.extend(value.clock_resolution.to_be_bytes());
        bytes.extend(value.clock_drift_rate.to_be_bytes());
        bytes.push(value.clock_type << 6);
        associate(ctx.ok_or(NULL)?, id, *b"taic", bytes, false, out)
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_item_set_property_tai_timestamp(
    ctx: Option<&mut Context>,
    id: u32,
    info: Option<&Timestamp>,
    out: Slot<'_>,
) -> Error {
    guarded(|| {
        let value = info.ok_or(NULL)?;
        let mut bytes = vec![0; 4];
        bytes.extend(
            heif_core::TaiTimestamp {
                tai_timestamp: value.tai_timestamp,
                synchronization_state: value.synchronization_state != 0,
                timestamp_generation_failure: value.timestamp_generation_failure != 0,
                timestamp_is_modified: value.timestamp_is_modified != 0,
            }
            .to_packet(),
        );
        associate(ctx.ok_or(NULL)?, id, *b"itai", bytes, false, out)
    })
}
