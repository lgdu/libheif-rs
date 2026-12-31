// SPDX-License-Identifier: LGPL-3.0-or-later
//! Staged item annotations. Opaque handles stay valid after the context is released.
use crate::{
    Error, Failure, NULL,
    context::{Context, Handle},
    ffi::*,
    guarded,
    image::Image,
    metadata::copy_string,
};
use heif_core::{ImageIndex, ItemMetadata, OmafProjection, RegionItem, RegionWriter, TextItem};
use std::{
    collections::BTreeMap,
    ffi::{CString, c_char},
    ptr,
    sync::{Arc, Mutex, MutexGuard},
};

mod regions;
fn lock<T>(p: &Mutex<T>) -> MutexGuard<'_, T> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}
impl crate::container::Settings {
    pub(crate) fn notes(&self) -> MutexGuard<'_, Notes> {
        lock(self.edits.get_or_init(Default::default))
    }
}

type Shared<T> = Arc<Mutex<T>>;
#[derive(Clone)]
enum Kind {
    Text(Shared<TextItem>),
    Region(Shared<RegionItem>),
}
struct Addition {
    parent: u32,
    kind: Kind,
}
#[derive(Default)]
pub(crate) struct Notes {
    pub(crate) last: u32,
    added: BTreeMap<u32, Addition>,
    properties: BTreeMap<u32, ItemMetadata>,
    pub(crate) mini: bool,
    pub(crate) unci: Option<crate::image::unci::Draft>,
    pub(crate) unci_grids: BTreeMap<u32, heif_core::uncompressed::Layout>,
}
impl Notes {
    // Reserve the same IDs in the regular still muxer before another image
    // or metadata item can take them. Final geometry is serialized at write.
    pub(crate) fn reserve(
        &self,
        through: u32,
        edits: &mut heif_core::StillEdits,
    ) -> Result<(), Error> {
        for (&id, a) in self.added.range((through + 1)..) {
            let (ty, label, relation, data) = match &a.kind {
                Kind::Text(t) => {
                    let v = lock(t);
                    (
                        *b"mime",
                        v.content_type.as_bytes().to_vec(),
                        *b"text",
                        v.text.as_bytes().to_vec(),
                    )
                }
                Kind::Region(_) => (*b"rgan", vec![], *b"cdsc", vec![0, 0, 0, 1, 0, 1, 0]),
            };
            edits
                .add_metadata(id, ty, &label, &[], data)
                .map_err(Failure::from)?;
            edits
                .reference(id, relation, id, &[a.parent])
                .map_err(Failure::from)?;
        }
        Ok(())
    }
    pub(crate) fn pending(&self, through: u32) -> Vec<u32> {
        self.added
            .keys()
            .copied()
            .filter(|&v| v > through)
            .collect()
    }
    pub(crate) fn kind(&self, id: u32) -> Option<u32> {
        self.added.get(&id).map(|a| {
            u32::from_be_bytes(match a.kind {
                Kind::Region(_) => *b"rgan",
                Kind::Text(_) => *b"mime",
            })
        })
    }

    pub(crate) fn write(&self, base: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        self.write_mode(base, None)
    }

    pub(crate) fn write_mode(
        &self,
        base: &[u8],
        limit: Option<usize>,
    ) -> Result<Option<Vec<u8>>, Error> {
        let file = self
            .unci
            .as_ref()
            .map(|v| v.encoder.snapshot())
            .transpose()
            .map_err(Failure::from)?;
        if self.added.is_empty() && self.properties.is_empty() {
            return Ok(file);
        }
        let base = file.as_deref().unwrap_or(base);
        let index = ImageIndex::parse(base).map_err(Failure::from)?;
        let mut w = match limit {
            Some(cap) => RegionWriter::preserving_media(base, cap),
            None => RegionWriter::new(base),
        }
        .map_err(Failure::from)?;
        for (&id, v) in &self.properties {
            // The image handle can predate a later taic/itai association.
            // A projection or content ID edit must not discard that clock.
            let current = index.item_metadata(id).map_err(Failure::from)?;
            let mut merged = v.clone();
            merged.clock = current.clock;
            merged.timestamp = current.timestamp;
            w.set_item_metadata(id, &merged).map_err(Failure::from)?
        }
        for (&id, a) in &self.added {
            if index.item(id).is_some() {
                match &a.kind {
                    Kind::Region(r) => w.replace_regions(id, &lock(r), Default::default()),
                    Kind::Text(t) => w.replace_text(id, &lock(t), Default::default()),
                }
                .map_err(Failure::from)?;
                continue;
            }
            let ids = [a.parent];
            let wrote = match &a.kind {
                Kind::Text(t) => w.add_text(&ids, &lock(t)),
                Kind::Region(r) => w.add_regions(&ids, &lock(r)),
            }
            .map_err(Failure::from)?;
            if wrote != id {
                return Err(BAD);
            }
        }
        Ok(Some(w.write().map_err(Failure::from)?))
    }
    fn add(&mut self, h: &Handle, kind: Kind) -> Result<u32, Error> {
        let idx = ImageIndex::parse(h.bytes()).map_err(Failure::from)?;
        let last = idx.items().last().ok_or(BAD)?.id;
        use crate::ids::{Ids, Namespace};
        let mut ids = Ids::default();
        ids.mark(Namespace::Item, last);
        ids.mark(Namespace::Item, self.last);
        if let Some(&id) = self.added.keys().next_back() {
            ids.mark(Namespace::Item, id);
        }
        let id = ids.next(Namespace::Item)?;
        if id > 65535 {
            return Err(BAD);
        }
        self.added.insert(
            id,
            Addition {
                parent: h.info.id,
                kind,
            },
        );
        Ok(id)
    }
}
fn item_ids(h: &Handle, regions: bool) -> Vec<u32> {
    let Ok(idx) = ImageIndex::parse(h.bytes()) else {
        return vec![];
    };
    let id = h.info.id;
    let mut ids: Vec<_> = if regions {
        idx.region_item_ids(id).collect()
    } else {
        idx.text_item_ids(id).collect()
    };
    ids.extend(h.settings().notes().added.iter().filter_map(|(&i, a)| {
        (a.parent == id && matches!(a.kind, Kind::Region(_)) == regions).then_some(i)
    }));
    ids.sort_unstable();
    ids.dedup();
    ids
}
macro_rules! enumerate {
    ($count:ident,$ids:ident,$regions:expr) => {
        get!($count, Handle, i32, 0, |h| item_ids(h, $regions).len()
            as i32);
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $ids(h: Option<&Handle>, out: *mut u32, n: i32) -> i32 {
            h.map_or(0, |h| {
                // SAFETY: the caller supplies n writable item IDs or a null pointer.
                unsafe { list(out, n.max(0) as usize, &item_ids(h, $regions)) as i32 }
            })
        }
    };
}
enumerate!(
    heif_image_handle_get_number_of_text_items,
    heif_image_handle_get_list_of_text_item_ids,
    false
);
enumerate!(
    heif_image_handle_get_number_of_region_items,
    heif_image_handle_get_list_of_region_item_ids,
    true
);

struct Text {
    id: u32,
    writable: bool,
    cell: Shared<TextItem>,
    _charge: Option<crate::limits::Reservation>,
}
release!(heif_text_item_release, Text);
get!(heif_text_item_get_id, Text, u32, 0, |t| t.id);
fn copied(v: &str) -> *const c_char {
    copy_string(CString::new(v).ok().as_ref())
}
get!(
    heif_text_item_get_content,
    Text,
    *const c_char,
    ptr::null(),
    |t| copied(&lock(&t.cell).text)
);
#[unsafe(no_mangle)]
extern "C" fn heif_context_get_text_item(
    c: Option<&Context>,
    id: u32,
    out: Option<&mut *mut Text>,
) -> Error {
    guarded(|| {
        let c = c.ok_or(NULL)?;
        let out = out.ok_or(NULL)?;
        *out = ptr::null_mut();
        let mut charge = None;
        let cell = if let Some(a) = c.settings.notes().added.get(&id) {
            let Kind::Text(t) = &a.kind else {
                return Err(Failure::NoItem.into());
            };
            t.clone()
        } else {
            let value = c.text_item(id)?;
            charge = Some(c.limits.retain(value.text.len())?);
            Arc::new(Mutex::new(value))
        };
        *out = owned(Text {
            id,
            cell,
            writable: c.authored(),
            _charge: charge,
        });
        Ok(())
    })
}
unsafe fn utf(p: *const c_char) -> Result<String, Error> {
    // SAFETY: non-null strings live for this call.
    unsafe { text(p) }
        .ok_or(NULL)?
        .into_string()
        .map_err(|_| BAD)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_add_text_item(
    h: Option<&Handle>,
    ty: *const c_char,
    msg: *const c_char,
    out: Option<&mut *mut Text>,
) -> Error {
    guarded(|| {
        let h = h.ok_or(NULL)?;
        // SAFETY: MIME type and message are terminated input strings.
        let t = unsafe {
            TextItem {
                content_type: utf(ty)?,
                text: utf(msg)?,
                language: None,
            }
        };
        let cell = Arc::new(Mutex::new(t));
        let id = h.settings().notes().add(h, Kind::Text(cell.clone()))?;
        if let Some(o) = out {
            *o = owned(Text {
                id,
                cell,
                writable: h.writing(),
                _charge: None,
            })
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_text_item_set_extended_language(
    t: Option<&Text>,
    lang: *const c_char,
    out: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let t = t.ok_or(NULL)?;
        // SAFETY: non-null language is a terminated string.
        let language = unsafe { utf(lang)? };
        let mut text = lock(&t.cell);
        if text.language.is_some() {
            return Err(crate::error(5, 0, c"Duplicate language"));
        }
        if !t.writable {
            return Err(crate::UNSUPPORTED);
        }
        text.language = Some(language);
        put(out, 1);
        Ok(())
    })
}
#[unsafe(no_mangle)]
extern "C" fn heif_text_item_get_property_extended_language(
    t: Option<&Text>,
    out: Option<&mut *mut c_char>,
) -> Error {
    guarded(|| {
        let out = out.ok_or(BAD)?;
        let text = lock(&t.ok_or(BAD)?.cell);
        let lang = text
            .language
            .as_deref()
            .ok_or(crate::error(2, 116, c"No language property"))?;
        *out = copied(lang).cast_mut();
        Ok(())
    })
}

fn metadata(h: &Handle) -> ItemMetadata {
    ImageIndex::parse(h.bytes())
        .and_then(|i| i.item_metadata(h.info.id))
        .unwrap_or_default()
}
fn pending(h: &Handle) -> Option<ItemMetadata> {
    lock(h.settings().edits.get()?)
        .properties
        .get(&h.info.id)
        .cloned()
}
fn read(h: &Handle) -> ItemMetadata {
    pending(h).unwrap_or_else(|| metadata(h))
}
fn change(h: &Handle, f: impl FnOnce(&mut ItemMetadata)) {
    f(h.settings()
        .notes()
        .properties
        .entry(h.info.id)
        .or_insert_with(|| metadata(h)))
}
pub(crate) fn component_id(h: &Handle, idx: u32, value: String) {
    change(h, |m| {
        let i = idx as usize;
        if i >= m.component_ids.len() {
            m.component_ids.resize(i + 1, String::new())
        }
        m.component_ids[i] = value
    })
}
fn projection(v: OmafProjection) -> i32 {
    match v {
        OmafProjection::Flat => 255,
        OmafProjection::Equirectangular => 0,
        OmafProjection::Cubemap => 1,
        OmafProjection::Reserved(n) => n.into(),
    }
}
pub(crate) fn attach(h: &Handle, img: &mut Image, index: Option<&ImageIndex<'_>>) {
    let m = pending(h)
        .or_else(|| index?.item_metadata(h.info.id).ok())
        .unwrap_or_default();
    img.extra.projection = Some(projection(m.projection));
    img.extra.content = m.content_id.and_then(|s| CString::new(s).ok());
    img.extra.tai = m.timestamp.map(|v| crate::metadata::Timestamp {
        version: 1,
        tai_timestamp: v.tai_timestamp,
        synchronization_state: v.synchronization_state.into(),
        timestamp_generation_failure: v.timestamp_generation_failure.into(),
        timestamp_is_modified: v.timestamp_is_modified.into(),
    });
}
get!(
    heif_image_handle_get_omaf_image_projection,
    Handle,
    i32,
    255,
    |h| projection(read(h).projection)
);
set!(
    heif_image_handle_set_omaf_image_projection,
    Handle,
    i32,
    |h, v| change(h, |m| m.projection = match v {
        0 => OmafProjection::Equirectangular,
        1 => OmafProjection::Cubemap,
        2..=31 => OmafProjection::Reserved(v as u8),
        _ => OmafProjection::Flat,
    })
);
get!(
    heif_image_handle_get_gimi_content_id,
    Handle,
    *const c_char,
    ptr::null(),
    |h| read(h).content_id.as_deref().map_or(ptr::null(), copied)
);
get!(
    heif_image_handle_has_gimi_component_content_ids,
    Handle,
    i32,
    0,
    |h| read(h).component_ids.len() as i32
);
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_set_gimi_content_id(h: Option<&Handle>, s: *const c_char) {
    if let Some(h) = h {
        // SAFETY: any supplied input string is terminated.
        change(h, |m| m.content_id = unsafe { utf(s) }.ok())
    }
}
#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_gimi_component_content_id(
    h: Option<&Handle>,
    idx: u32,
) -> *const c_char {
    h.map_or(ptr::null(), |h| {
        read(h)
            .component_ids
            .get(idx as usize)
            .map_or(ptr::null(), |s| copied(s))
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_set_gimi_component_content_id(
    h: Option<&Handle>,
    idx: u32,
    s: *const c_char,
) {
    if let Some(h) = h.filter(|_| idx < 256) {
        // SAFETY: non-null input is a terminated string. A null pointer
        // is a no-op and must not grow or erase the component ID table.
        if let Ok(value) = unsafe { utf(s) } {
            component_id(h, idx, value);
        }
    }
}

#[test]
fn still_edits_are_lazy_and_shared_after_context_release() {
    let raw = heif_core::uncompressed::Layout::mono(8)
        .blank(8, 8)
        .unwrap()
        .encode()
        .unwrap();
    let c = Context::test_open(raw, 0);
    let first = c.test_primary();
    let second = c.test_primary();
    assert!(read(&first).component_ids.is_empty());
    assert!(c.settings.tracks.get().is_none());
    assert!(c.settings.edits.get().is_none());
    drop(c);
    component_id(&first, 0, "luma".to_owned());
    drop(first);
    assert_eq!(read(&second).component_ids, ["luma"]);
    assert!(second.settings().tracks.get().is_none());
}

#[test]
fn upstream_retained_text_budget() {
    let raw = heif_core::uncompressed::Layout::mono(8)
        .blank(8, 8)
        .unwrap()
        .encode()
        .unwrap();
    let mut w = RegionWriter::new(&raw).unwrap();
    for ch in ["a", "b"] {
        w.add_text(
            &[1],
            &TextItem {
                content_type: "text/plain".into(),
                language: None,
                text: ch.repeat(32),
            },
        )
        .unwrap();
    }
    let c = Context::test_open(w.write().unwrap(), 0);
    // SAFETY: no concurrent users of this private test context.
    unsafe { c.limits.test_update(|l| l.max_total_memory = 48) };
    let read = |id| {
        let mut text = ptr::null_mut();
        let e = heif_context_get_text_item(Some(&c), id, Some(&mut text));
        if text.is_null() {
            Err((e.code, e.subcode))
        } else {
            // SAFETY: unique ownership returned by heif_context_get_text_item.
            Ok(unsafe { Box::from_raw(text) })
        }
    };
    let a = read(2).unwrap();
    assert_eq!(lock(&a.cell).text, "a".repeat(32));
    assert_eq!(read(3).err(), Some((6, 1000)));
    drop(a);
    assert_eq!(lock(&read(3).unwrap().cell).text, "b".repeat(32));
}
