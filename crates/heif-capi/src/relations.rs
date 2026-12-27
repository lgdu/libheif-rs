// SPDX-License-Identifier: LGPL-3.0-or-later
//! The relationship APIs use item IDs, not indices in the visible image list.
//! Re-resolve links within the document retained by the incoming handle.
use crate::{Error, Failure, NULL, context::Handle, guarded};
use heif_core::{DepthRepresentation, ImageIndex};
use std::ffi::{CString, c_char, c_int};
use std::ptr;

mod nested;
pub(crate) mod tiles;

const OMIT_ALPHA: c_int = 2;
const OMIT_DEPTH: c_int = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Thumbnail,
    Auxiliary(c_int),
    Depth,
}

fn linked(handle: &Handle, link: Link) -> Result<Vec<u32>, Failure> {
    let index = ImageIndex::parse(handle.bytes())?;
    let id = handle.info.id;
    let mut ids: Vec<_> = match link {
        Link::Thumbnail => index.thumbnails(id).collect(),
        Link::Depth => index.depth_image_id(id)?.into_iter().collect(),
        Link::Auxiliary(filter) => {
            // A filter bit of 1 is unused. Unknown bits do not exclude any
            // auxiliary images. Apple gain maps are ordinary auxiliary items.
            let mut ids: Vec<_> = index.auxiliary_images(id).collect();
            if filter & OMIT_ALPHA != 0 {
                let alpha = index.alpha_image_id(id)?;
                ids.retain(|&id| Some(id) != alpha);
            }
            if filter & OMIT_DEPTH != 0 {
                let depth = index.depth_image_id(id)?;
                ids.retain(|&id| Some(id) != depth);
            }
            ids
        }
    };
    // 1.23.7 attaches images by item ID, irrespective of iref record order.
    ids.sort_unstable();
    Ok(ids)
}

unsafe fn count(handle: *const Handle, link: Link) -> c_int {
    // SAFETY: non-null input denotes a live image handle throughout the call.
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    let mut n = 0;
    guarded(|| {
        n = linked(handle, link)?.len() as c_int;
        Ok(())
    });
    n
}

unsafe fn list(handle: *const Handle, link: Link, out: *mut u32, cap: c_int) -> c_int {
    if out.is_null() || cap <= 0 {
        return 0;
    }
    // SAFETY: caller holds the handle until the query returns.
    let Some(handle) = (unsafe { handle.as_ref() }) else {
        return 0;
    };
    let mut n = 0;
    guarded(|| {
        let ids = linked(handle, link)?;
        n = ids.len().min(cap as usize);
        // SAFETY: caller provides cap writable IDs, disjoint from our vector.
        unsafe { ptr::copy_nonoverlapping(ids.as_ptr(), out, n) };
        Ok(())
    });
    n as c_int
}

unsafe fn acquire(handle: *const Handle, link: Link, id: u32, out: *mut *mut Handle) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller provides a live handle and one writable result.
        let handle = unsafe { handle.as_ref() }.ok_or(NULL)?;
        if link != Link::Thumbnail {
            // SAFETY: the auxiliary and depth APIs clear the output even if
            // the requested child is not linked to this parent.
            unsafe { out.write(ptr::null_mut()) };
        }
        if !linked(handle, link)?.contains(&id) {
            return Err(Failure::NoItem.into());
        }
        // SAFETY: thumbnail acquisition also clears the pointer on an item error.
        unsafe { out.write(ptr::null_mut()) };
        let child = Box::new(handle.related(id)?);
        // SAFETY: ownership of the new handle passes to the caller.
        unsafe { out.write(Box::into_raw(child)) };
        Ok(())
    })
}

macro_rules! relationship {
    ($count:ident, $list:ident, $acquire:ident, $link:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $count(h: *const Handle) -> c_int {
            // SAFETY: forward the public handle contract.
            unsafe { count(h, $link) }
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $list(h: *const Handle, out: *mut u32, cap: c_int) -> c_int {
            // SAFETY: forward the public result buffer and capacity.
            unsafe { list(h, $link, out, cap) }
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $acquire(h: *const Handle, id: u32, out: *mut *mut Handle) -> Error {
            // SAFETY: the C caller provides writable storage for a child handle.
            unsafe { acquire(h, $link, id, out) }
        }
    };
}

relationship!(
    heif_image_handle_get_number_of_thumbnails,
    heif_image_handle_get_list_of_thumbnail_IDs,
    heif_image_handle_get_thumbnail,
    Link::Thumbnail
);
relationship!(
    heif_image_handle_get_number_of_depth_images,
    heif_image_handle_get_list_of_depth_image_IDs,
    heif_image_handle_get_depth_image_handle,
    Link::Depth
);

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_has_depth_image(h: *const Handle) -> c_int {
    // SAFETY: the C caller provides a live handle.
    unsafe { count(h, Link::Depth) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_number_of_auxiliary_images(
    h: *const Handle,
    filter: c_int,
) -> c_int {
    // SAFETY: the C caller provides a live handle.
    unsafe { count(h, Link::Auxiliary(filter)) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_list_of_auxiliary_image_IDs(
    h: *const Handle,
    filter: c_int,
    out: *mut u32,
    cap: c_int,
) -> c_int {
    // SAFETY: the C caller provides a live handle and room for cap IDs.
    unsafe { list(h, Link::Auxiliary(filter), out, cap) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_auxiliary_image_handle(
    h: *const Handle,
    id: u32,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: forward the child handle result slot.
    unsafe { acquire(h, Link::Auxiliary(0), id, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_auxiliary_type(
    h: *const Handle,
    out: *mut *const c_char,
) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller supplies one pointer slot and a live image handle.
        unsafe { out.write(ptr::null()) };
        // SAFETY: the handle remains live throughout the call.
        let h = unsafe { h.as_ref() }.ok_or(NULL)?;
        let idx = ImageIndex::parse(h.bytes()).map_err(Failure::from)?;
        let id = h.info.id;
        let name = if idx.item(id).is_some_and(|i| i.is_auxiliary) {
            idx.auxiliary_type(id).map_err(Failure::from)?
        } else {
            b""
        };
        let name = CString::new(name).map_err(|_| Failure::Invalid)?;
        // SAFETY: this newly allocated string is owned by the caller until
        // either spelling of the auxiliary type release function is used.
        unsafe { out.write(name.into_raw()) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_release_auxiliary_type(
    _h: *const Handle,
    out: *mut *const c_char,
) {
    // SAFETY: the caller passes the writable result slot of get_auxiliary_type.
    if let Some(slot) = unsafe { out.as_mut() } {
        let name = std::mem::replace(slot, ptr::null());
        if !name.is_null() {
            // SAFETY: get_auxiliary_type transferred an unmodified CString.
            drop(unsafe { CString::from_raw(name.cast_mut()) });
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_free_auxiliary_types(
    h: *const Handle,
    out: *mut *const c_char,
) {
    // SAFETY: deprecated spelling of the same API.
    unsafe { heif_image_handle_release_auxiliary_type(h, out) }
}

#[repr(C)]
pub(crate) struct DepthInfo {
    pub(crate) version: u8,
    pub(crate) has_z_near: u8,
    pub(crate) has_z_far: u8,
    pub(crate) has_d_min: u8,
    pub(crate) has_d_max: u8,
    pub(crate) z_near: f64,
    pub(crate) z_far: f64,
    pub(crate) d_min: f64,
    pub(crate) d_max: f64,
    pub(crate) depth_representation_type: u32,
    pub(crate) disparity_reference_view: u32,
    pub(crate) depth_nonlinear_representation_model_size: u32,
    pub(crate) depth_nonlinear_representation_model: *mut u8,
}

#[cfg(test)]
impl Default for DepthInfo {
    fn default() -> Self {
        // SAFETY: all fields are integers, f64s, or nullable pointers. The
        // C layout test uses this instance only to take field addresses.
        unsafe { std::mem::zeroed() }
    }
}

impl From<DepthRepresentation> for DepthInfo {
    fn from(info: DepthRepresentation) -> Self {
        Self {
            version: 1,
            has_z_near: u8::from(info.z_near.is_some()),
            has_z_far: u8::from(info.z_far.is_some()),
            has_d_min: u8::from(info.d_min.is_some()),
            has_d_max: u8::from(info.d_max.is_some()),
            z_near: info.z_near.unwrap_or_default(),
            z_far: info.z_far.unwrap_or_default(),
            d_min: info.d_min.unwrap_or_default(),
            d_max: info.d_max.unwrap_or_default(),
            depth_representation_type: info.kind as u32,
            disparity_reference_view: info.disparity_reference_view.unwrap_or_default(),
            // libheif 1.23.7 exposes the representation type but does not
            // attach the optional curve data to its C representation.
            depth_nonlinear_representation_model_size: 0,
            depth_nonlinear_representation_model: ptr::null_mut(),
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_depth_image_representation_info(
    h: *const Handle,
    _id: u32,
    out: *mut *const DepthInfo,
) -> c_int {
    if out.is_null() {
        return 0;
    }
    // SAFETY: out is a live result slot.
    unsafe { out.write(ptr::null()) };
    let mut found = 0;
    guarded(|| {
        // SAFETY: caller retains this handle for the query.
        let h = unsafe { h.as_ref() }.ok_or(NULL)?;
        let index = ImageIndex::parse(h.bytes()).map_err(Failure::from)?;
        // The parameter depth_image_id is unused in 1.23.7. Accept either
        // a master or the depth image itself, per the pre-1.11 API.
        let mut master = h.info.id;
        for edge in index
            .references()
            .filter(|e| e.from == h.info.id && &e.kind == b"auxl")
        {
            if index.depth_image_id(edge.to).map_err(Failure::from)? == Some(h.info.id) {
                master = edge.to;
                break;
            }
        }
        if let Some(depth) = index.depth_representation(master).map_err(Failure::from)? {
            // SAFETY: transfer an independent result object into the caller's slot.
            unsafe { out.write(Box::into_raw(Box::new(DepthInfo::from(depth)))) };
            found = 1;
        }
        Ok(())
    });
    found
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_depth_representation_info_free(info: *const DepthInfo) {
    if !info.is_null() {
        // SAFETY: returned by get_depth_image_representation_info, released once.
        drop(unsafe { Box::from_raw(info.cast_mut()) });
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Tiling {
    pub(crate) version: i32,
    pub(crate) num_columns: u32,
    pub(crate) num_rows: u32,
    pub(crate) tile_width: u32,
    pub(crate) tile_height: u32,
    pub(crate) image_width: u32,
    pub(crate) image_height: u32,
    pub(crate) top_offset: u32,
    pub(crate) left_offset: u32,
    pub(crate) number_of_extra_dimensions: u8,
    pub(crate) extra_dimension_size: [u32; 8],
}
