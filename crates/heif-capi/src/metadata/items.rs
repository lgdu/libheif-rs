// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;
use std::ffi::c_void;

unsafe extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

// The original release calls receive no size. Use the C allocator for the
// two flat byte and ID arrays crossing these APIs, including a releasable
// allocation for empty data. Never reconstruct a Vec from a foreign length.
pub(super) fn allocated<T: Copy>(data: &[T]) -> Result<*mut T, Error> {
    // SAFETY: input is a valid slice, malloc supports alignment of u8/u32.
    let out = unsafe { malloc(std::mem::size_of_val(data).max(1)) }.cast::<T>();
    if out.is_null() {
        return Err(crate::ALLOCATION);
    }
    // SAFETY: fresh allocation, disjoint from the source and large enough.
    unsafe {
        ptr::copy_nonoverlapping(data.as_ptr(), out, data.len());
    }
    Ok(out)
}

pub(super) unsafe fn release<T>(slot: *mut *mut T) {
    // SAFETY: caller supplies a writable slot containing a result of
    // allocated() or null. Clear it so a second release is a no-op.
    if let Some(slot) = unsafe { slot.as_mut() } {
        let old = std::mem::replace(slot, ptr::null_mut());
        // SAFETY: only pointers returned by malloc (or null) are accepted.
        unsafe {
            free(old.cast());
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_get_number_of_items(ctx: Option<&Context>) -> i32 {
    let Some(c) = ctx else { return 0 };
    if let Some(e) = c.early_items() {
        return e.metadata_count() as i32;
    }
    index(c).map_or(0, |i| {
        (i.items().len()
            + c.settings
                .notes()
                .pending(i.items().last().map_or(0, |v| v.id))
                .len()) as i32
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_list_of_item_IDs(
    ctx: Option<&Context>,
    out: *mut u32,
    count: i32,
) -> i32 {
    if let Some(e) = ctx.and_then(Context::early_items) {
        // SAFETY: caller supplies count writable ID slots.
        return unsafe { write_ids(out, count, e.metadata_ids()) };
    }
    let Some(index) = ctx.and_then(|c| index(c).ok()) else {
        return 0;
    };
    let pending = ctx.map_or_else(Vec::new, |c| {
        c.settings
            .notes()
            .pending(index.items().last().map_or(0, |v| v.id))
    });
    // SAFETY: the output span is provided by the C caller.
    unsafe {
        write_ids(
            out,
            count,
            index.items().iter().map(|item| item.id).chain(pending),
        )
    }
}

fn item(ctx: &Context, id: u32) -> Option<ItemInfo> {
    ctx.primary_entry()
        .filter(|entry| entry.id == id)
        .or_else(|| index(ctx).ok()?.item(id).copied())
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_get_item_type(ctx: Option<&Context>, id: u32) -> u32 {
    ctx.and_then(|c| {
        if let Some(e) = c.early_items() {
            return e.metadata_kind(id).map(u32::from_be_bytes);
        }
        item(c, id)
            .map(|i| u32::from_be_bytes(i.kind))
            .or_else(|| c.settings.notes().kind(id))
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
extern "C" fn heif_item_is_item_hidden(ctx: Option<&Context>, id: u32) -> i32 {
    ctx.and_then(|c| item(c, id)).is_none_or(|i| i.hidden) as i32
}

fn staged_names(e: &heif_core::StillEdits, id: u32) -> Option<Names<'_>> {
    let (name, mut fields) = e.metadata_fields(id)?;
    let mut result = Names {
        name,
        ..Default::default()
    };
    match &e.metadata_kind(id)? {
        b"mime" => {
            result.mime = field(&mut fields);
            result.encoding = field(&mut fields);
        }
        b"uri " => result.uri = field(&mut fields),
        _ => {}
    }
    Some(result)
}

macro_rules! name {
    ($api:ident, $field:ident $(, $kind:literal)?) => {
        #[unsafe(no_mangle)]
        extern "C" fn $api(ctx: Option<&Context>, id: u32) -> *const c_char {
            let Some(ctx) = ctx else { return ptr::null() };
            if let Some(e) = ctx.early_items() {
                $(if e.metadata_kind(id).as_ref() != Some($kind) { return ptr::null(); })?
                return staged_names(e, id).map_or(ptr::null(), |s| ctx.string(s.$field));
            }
            let Some(i) = item(ctx, id) else { return ptr::null() };
            $(if &i.kind != $kind { return ptr::null(); })?
            Names::read(ctx.bytes(), &i).map_or(ptr::null(), |s| ctx.string(s.$field))
        }
    };
}
name!(heif_item_get_item_name, name);
name!(heif_item_get_mime_item_content_type, mime, b"mime");
name!(heif_item_get_mime_item_content_encoding, encoding, b"mime");
name!(heif_item_get_uri_item_uri_type, uri, b"uri ");

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_item_references(
    ctx: Option<&Context>,
    from: u32,
    group: i32,
    kind: *mut u32,
    out: *mut *mut u32,
) -> usize {
    let Ok(group) = usize::try_from(group) else {
        return 0;
    };
    let Some(index) = ctx.and_then(|c| index(c).ok()) else {
        return 0;
    };
    let Some((ty, ids)) = index.reference_groups(from).nth(group) else {
        return 0;
    };
    if !out.is_null() {
        let Ok(refs) = allocated(&ids) else { return 0 };
        // SAFETY: caller grants a single writable pointer.
        unsafe {
            out.write(refs);
        }
    }
    if !kind.is_null() {
        // SAFETY: optional fourcc destination in caller storage.
        unsafe {
            kind.write(u32::from_be_bytes(ty));
        }
    }
    ids.len()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_release_item_references(_ctx: *const Context, out: *mut *mut u32) {
    // SAFETY: accepts the output slot of the preceding API.
    unsafe {
        release(out);
    }
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn heif_item_get_item_data(
    ctx: Option<&Context>,
    id: u32,
    method: *mut u32,
    out: *mut *mut u8,
    size: *mut usize,
) -> Error {
    guarded(|| {
        if !out.is_null() && size.is_null() {
            return Err(NULL);
        }
        // SAFETY: valid optional output slots belong to the caller.
        unsafe {
            if !out.is_null() {
                out.write(ptr::null_mut());
            }
            if !size.is_null() {
                size.write(0);
            }
        }
        let ctx = ctx.ok_or(NULL)?;
        let coding = if let Some(e) = ctx.early_items() {
            Coding::new(staged_names(e, id).ok_or(Failure::NoItem)?)
        } else {
            let i = item(ctx, id).ok_or(Failure::NoItem)?;
            compression(ctx.bytes(), &i)?
        };
        let encoding = coding.id;
        if method.is_null() && encoding != 0 && super::method(encoding).is_none() {
            return Err(COMPRESSION);
        }
        if encoding == 0 && !method.is_null() {
            // libheif reports "off" even if the uncompressed extent read fails.
            // SAFETY: method is an optional caller-owned output slot.
            unsafe {
                method.write(0);
            }
        }
        let data = ctx.item_data(id)?;
        let data = if method.is_null() {
            unpack(coding, data, &ctx.limits, &ctx.settings)?
        } else {
            data
        };
        // SAFETY: independently optional result pointers. This is the last
        // fallible operation, so an allocated array cannot leak on error.
        unsafe {
            if !out.is_null() {
                out.write(allocated(&data)?);
            }
            if !size.is_null() {
                size.write(data.len());
            }
            if !method.is_null() {
                method.write(encoding);
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn heif_release_item_data(_ctx: *const Context, out: *mut *mut u8) {
    // SAFETY: accepts the output slot of heif_item_get_item_data.
    unsafe {
        release(out);
    }
}
