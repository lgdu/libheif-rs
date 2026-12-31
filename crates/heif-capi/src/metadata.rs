// SPDX-License-Identifier: LGPL-3.0-or-later
//! Read-only item graph, metadata blocks and their ordered properties.
//! Item IDs identify entries in iinf. Property IDs index the item's own
//! associations in file order (one-based), not the global ipco table.

use heif_core::{BoxView, ImageIndex};

/// A borrowed view valid while the corresponding input remains live.
pub(crate) fn properties(data: &[u8], id: u32) -> Vec<BoxView<'_>> {
    ImageIndex::parse_for_libheif(data)
        .and_then(|index| index.associated_properties(id))
        .unwrap_or_default()
}

/// Resolve profiles, sensor metadata and annotations from the same immutable
/// document. A streamed decode may have read just one item into a new packet.
/// ICC ranges in the handle must still refer to the original document.
pub(crate) fn attach_decoded(
    h: &crate::context::Handle,
    img: &mut crate::image::Image,
    ignore_transformations: bool,
    index: Option<ImageIndex<'_>>,
) -> Result<(), crate::Error> {
    let index = index.or_else(|| ImageIndex::parse(h.bytes()).ok());
    let props = match &index {
        Some(i) => i.associated_properties(h.info.id).unwrap_or_default(),
        // Capture has always accepted incomplete grids. Profiles and
        // annotations still require a valid strict index.
        None => properties(h.bytes(), h.info.id),
    };
    h.profile_cache.get_or_init(|| {
        index
            .as_ref()
            .map(|i| h.parse_profiles(i, &props))
            .unwrap_or_default()
    });
    img.set_profiles(h)?;
    if img.camera.is_some()
        || props.iter().any(|p| {
            matches!(
                &p.kind,
                b"cmin" | b"cmex" | b"uuid" | b"splz" | b"sbpm" | b"snuc"
            )
        })
    {
        crate::capture::attach(h, img, ignore_transformations, index.as_ref(), &props);
    }
    let notes = index.as_ref().filter(|_| {
        props
            .iter()
            .any(|p| matches!(&p.kind, b"taic" | b"itai" | b"prfr" | b"uuid"))
    });
    crate::annotations::attach(h, img, notes);
    Ok(())
}

#[repr(C)]
pub(crate) struct UserDescription {
    pub(crate) version: i32,
    pub(crate) lang: *const std::ffi::c_char,
    pub(crate) name: *const std::ffi::c_char,
    pub(crate) description: *const std::ffi::c_char,
    pub(crate) tags: *const std::ffi::c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct ClockInfo {
    pub(crate) version: u8,
    pub(crate) time_uncertainty: u64,
    pub(crate) clock_resolution: u32,
    pub(crate) clock_drift_rate: i32,
    pub(crate) clock_type: u8,
}

impl Default for ClockInfo {
    fn default() -> Self {
        Self {
            version: 1,
            time_uncertainty: u64::MAX,
            clock_resolution: 0,
            clock_drift_rate: i32::MAX,
            clock_type: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Timestamp {
    pub(crate) version: u8,
    pub(crate) tai_timestamp: u64,
    pub(crate) synchronization_state: u8,
    pub(crate) timestamp_generation_failure: u8,
    pub(crate) timestamp_is_modified: u8,
}

impl Default for Timestamp {
    fn default() -> Self {
        Self {
            version: 1,
            tai_timestamp: 0,
            synchronization_state: 0,
            timestamp_generation_failure: 0,
            timestamp_is_modified: 0,
        }
    }
}

mod blocks;
mod items;
pub(crate) fn copy_string(s: Option<&std::ffi::CString>) -> *const std::ffi::c_char {
    s.and_then(|s| items::allocated(s.as_bytes_with_nul()).ok())
        .map_or(std::ptr::null(), |p| p.cast())
}
pub(crate) mod property;
mod tai;
#[cfg(all(test, feature = "header-compression"))]
mod upstream;

use crate::{
    Error, Failure, NULL,
    context::{Context, Handle},
    error, guarded,
};
use heif_core::{Boxes, ItemInfo};
use std::ffi::{CStr, c_char};
use std::ptr;

const NOT_FOUND: Error = error(2, 116, c"No properties assigned to item");
const INVALID_PROPERTY: Error = error(5, 2007, c"Invalid property");
const COMPRESSION: Error = error(3, 3005, c"Unsupported header compression method");

/// Names remain arbitrary bytes. ISO BMFF strings are not guaranteed to be UTF-8.
#[derive(Default)]
struct Names<'a> {
    name: &'a [u8],
    mime: &'a [u8],
    encoding: &'a [u8],
    uri: &'a [u8],
}

fn field<'a>(data: &mut &'a [u8]) -> &'a [u8] {
    // Match BitstreamRange::read_string: an absent trailing field is empty,
    // and the last byte of a box is treated as its implicit terminator.
    let n = data
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(data.len().saturating_sub(1));
    let (value, rest) = data.split_at(n);
    *data = rest.get(1..).unwrap_or_default();
    value
}

impl<'a> Names<'a> {
    fn read(data: &'a [u8], item: &ItemInfo) -> Option<Self> {
        let find = |data: &'a [u8], kind| {
            Boxes::new(data)
                .flatten()
                .find(|b| b.kind == kind)
                .map(|b| b.payload)
        };
        let meta = find(data, *b"meta")?.get(4..)?;
        let table = find(meta, *b"iinf")?;
        let skip = if table.first() == Some(&0) { 6 } else { 8 };
        for entry in Boxes::new(table.get(skip..)?) {
            let b = entry.ok()?.payload;
            let (id, start) = match b.first()? {
                2 => (u16::from_be_bytes(b.get(4..6)?.try_into().ok()?) as u32, 12),
                3 => (u32::from_be_bytes(b.get(4..8)?.try_into().ok()?), 14),
                _ => continue,
            };
            if id != item.id {
                continue;
            }
            let mut fields = b.get(start..)?;
            let mut names = Self {
                name: field(&mut fields),
                ..Self::default()
            };
            match &item.kind {
                b"mime" => {
                    names.mime = field(&mut fields);
                    names.encoding = field(&mut fields);
                }
                b"uri " => names.uri = field(&mut fields),
                _ => (),
            }
            return Some(names);
        }
        None
    }
}

/// Minimized metadata has no slot for a name or arbitrary MIME encoding.
/// Return true only for a representable compressed XMP item.
pub(crate) fn mini_fields(data: &[u8], item: &ItemInfo) -> Option<bool> {
    let fields = Names::read(data, item)?;
    if !fields.name.is_empty() {
        return None;
    }
    match &item.kind {
        b"av01" | b"hvc1" | b"Exif" => Some(false),
        b"mime" if fields.mime == b"application/rdf+xml" => match fields.encoding {
            b"" => Some(false),
            b"deflate" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn method(id: u32) -> Option<(heif_core::TextCompression, &'static [u8])> {
    use heif_core::TextCompression as Method;
    if !cfg!(feature = "header-compression") {
        return None;
    }
    match id {
        3 => Some((Method::Deflate, b"deflate")),
        4 => Some((Method::Zlib, b"compress_zlib")),
        5 => Some((Method::Brotli, b"br")),
        _ => None,
    }
}

fn unpack(
    id: u32,
    data: Vec<u8>,
    budget: &crate::limits::Budget,
    settings: &crate::container::Settings,
) -> Result<Vec<u8>, Error> {
    use std::sync::atomic::Ordering;
    if id == 0 {
        return Ok(data);
    }
    let (codec, _) = method(id).ok_or(COMPRESSION)?;
    let total = budget.snapshot().max_total_memory;
    let work = &settings.metadata_work;
    let mut limit = budget.input_limit().saturating_sub(data.len());
    if total != 0 {
        let left = total.saturating_sub(work.load(Ordering::Relaxed));
        limit = limit.min(usize::try_from(left).unwrap_or(usize::MAX));
    }
    let out = codec.unpack(&data, limit).map_err(Failure::from)?;
    if total != 0 {
        let mut n = work.load(Ordering::Relaxed);
        loop {
            let next = n
                .checked_add(out.len() as u64)
                .filter(|&v| v <= total)
                .ok_or(Failure::Limit)?;
            match work.compare_exchange_weak(n, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(value) => n = value,
            }
        }
    }
    Ok(out)
}

fn compression(data: &[u8], item: &ItemInfo) -> Result<u32, Error> {
    if item.protected {
        return Err(crate::UNSUPPORTED);
    }
    if &item.kind != b"mime" {
        return Ok(0);
    }
    let names = Names::read(data, item).ok_or(Failure::Invalid)?;
    Ok(compression_name(names.encoding))
}

fn compression_name(name: &[u8]) -> u32 {
    match name {
        b"" | b"identity" => 0,
        b"compress_zlib" => 4,
        b"deflate" => 3,
        b"br" => 5,
        _ => 2,
    }
}

fn index(ctx: &Context) -> Result<ImageIndex<'_>, Error> {
    Ok(ImageIndex::parse_for_libheif(ctx.bytes()).map_err(Failure::from)?)
}

// SAFETY contract: when supplied, out holds room for count IDs. Optional
// null count queries are handled by the caller, as not all APIs permit them.
unsafe fn write_ids(out: *mut u32, count: i32, ids: impl Iterator<Item = u32>) -> i32 {
    if out.is_null() || count <= 0 {
        return 0;
    }
    let mut written = 0;
    for id in ids.take(count as usize) {
        // SAFETY: the caller provides count writable elements.
        unsafe {
            out.add(written).write(id);
        }
        written += 1;
    }
    written as i32
}

impl Default for UserDescription {
    fn default() -> Self {
        Self {
            version: 1,
            lang: ptr::null(),
            name: ptr::null(),
            description: ptr::null(),
            tags: ptr::null(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn item_strings_keep_arbitrary_bytes_and_missing_encoding() {
        let mut names: &[u8] = b"na\xffme\0image/svg+xml\0";
        assert_eq!(field(&mut names), b"na\xffme");
        assert_eq!(field(&mut names), b"image/svg+xml");
        assert!(field(&mut names).is_empty());
    }

    #[test]
    fn negative_and_short_list_capacities() {
        let mut ids = [u32::MAX; 2];
        // SAFETY: both list lengths fit (negative length writes zero).
        unsafe {
            assert_eq!(write_ids(ids.as_mut_ptr(), -1, 1..=3), 0);
            assert_eq!(write_ids(ids.as_mut_ptr(), 1, 7..=12), 1);
        }
        assert_eq!(ids, [7, u32::MAX]);
    }
}
