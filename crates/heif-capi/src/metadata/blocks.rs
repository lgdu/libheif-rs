// SPDX-License-Identifier: LGPL-3.0-or-later
use super::*;

#[unsafe(no_mangle)]
extern "C" fn heif_metadata_compression_method_supported(method: u32) -> i32 {
    i32::from(matches!(method, 0 | 1) || super::method(method).is_some())
}

/// Metadata are non-image items referencing the selected image via cdsc.
/// A bare iinf entry does not make a block visible or load its payload.
fn blocks<'a>(
    index: &'a ImageIndex<'_>,
    image: u32,
    filter: Option<&[u8]>,
) -> impl Iterator<Item = &'a ItemInfo> {
    index.items().iter().flat_map(move |item| {
        let visible = (!item.is_image || &item.kind == b"lhv1")
            && &item.kind != b"rgan"
            && filter.is_none_or(|kind| kind == item.kind);
        let matches = if visible {
            index
                .reference_groups(item.id)
                .find(|(ty, _)| ty == b"cdsc")
                .map_or(0, |(_, targets)| {
                    targets.iter().filter(|&&to| to == image).count()
                })
        } else {
            0
        };
        std::iter::repeat_n(item, matches)
    })
}

fn block(image: &Handle, id: u32) -> Option<ItemInfo> {
    let index = ImageIndex::parse(image.bytes()).ok()?;
    blocks(&index, image.info.id, None)
        .find(|entry| entry.id == id)
        .copied()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_number_of_metadata_blocks(
    image: Option<&Handle>,
    filter: *const c_char,
) -> i32 {
    let Some(image) = image else { return 0 };
    let Ok(index) = ImageIndex::parse(image.bytes()) else {
        return 0;
    };
    let filter = (!filter.is_null()).then(|| {
        // SAFETY: caller owns the NUL-terminated optional type filter.
        unsafe { CStr::from_ptr(filter) }.to_bytes()
    });
    blocks(&index, image.info.id, filter).count() as i32
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_list_of_metadata_block_IDs(
    image: Option<&Handle>,
    filter: *const c_char,
    out: *mut u32,
    count: i32,
) -> i32 {
    let Some(image) = image else { return 0 };
    let Ok(index) = ImageIndex::parse(image.bytes()) else {
        return 0;
    };
    let filter = (!filter.is_null()).then(|| {
        // SAFETY: caller owns the NUL-terminated optional type filter.
        unsafe { CStr::from_ptr(filter) }.to_bytes()
    });
    // SAFETY: the caller provides the writable output span.
    unsafe {
        write_ids(
            out,
            count,
            blocks(&index, image.info.id, filter).map(|item| item.id),
        )
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_metadata_type(
    image: Option<&Handle>,
    id: u32,
) -> *const c_char {
    let Some(image) = image else {
        return ptr::null();
    };
    block(image, id).map_or(ptr::null(), |item| image.string(&item.kind))
}

fn names(image: &Handle, id: u32) -> Option<Names<'_>> {
    Names::read(image.bytes(), &block(image, id)?)
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_metadata_content_type(
    image: Option<&Handle>,
    id: u32,
) -> *const c_char {
    let Some(image) = image else {
        return ptr::null();
    };
    names(image, id).map_or(ptr::null(), |s| image.string(s.mime))
}

#[unsafe(no_mangle)]
extern "C" fn heif_image_handle_get_metadata_item_uri_type(
    image: Option<&Handle>,
    id: u32,
) -> *const c_char {
    let Some(image) = image else {
        return ptr::null();
    };
    names(image, id).map_or(ptr::null(), |s| image.string(s.uri))
}

fn load(image: &Handle, id: u32) -> Result<Vec<u8>, Error> {
    let i = block(image, id).ok_or(Failure::NoItem)?;
    let encoding = compression(image.bytes(), &i)?;
    match encoding.id {
        0 => (),
        id if method(id).is_some() => (),
        2 => return Err(error(4, 3000, c"Unsupported codec")),
        _ => return Err(error(4, 3005, c"Unsupported compression method")),
    }
    unpack(
        encoding,
        image.item_data(id)?,
        image.limits(),
        image.settings(),
    )
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn heif_image_handle_get_metadata_size(
    image: Option<&Handle>,
    id: u32,
) -> usize {
    image
        .and_then(|img| load(img, id).ok())
        .map_or(0, |data| data.len())
}

#[unsafe(no_mangle)]
pub(super) unsafe extern "C" fn heif_image_handle_get_metadata(
    image: Option<&Handle>,
    id: u32,
    out: *mut std::ffi::c_void,
) -> Error {
    guarded(|| {
        let data = load(image.ok_or(NULL)?, id)?;
        if data.is_empty() {
            return Ok(());
        }
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller allocates at least get_metadata_size(id) bytes.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), out.cast(), data.len());
        }
        Ok(())
    })
}
