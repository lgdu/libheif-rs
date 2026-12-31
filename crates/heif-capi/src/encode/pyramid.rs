// SPDX-License-Identifier: LGPL-3.0-or-later
//! Experimental 1.23.7 pyramid API. Stable entity groups stay available in
//! the normal build. The optional layer allocation owns all returned data.
use super::{Context, Error, Failure, INVALID, NULL, Ordering, error, guarded};
use heif_core::ImageIndex;
use std::{ptr, slice};

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_add_pyramid_entity_group(
    ctx: Option<&mut Context>,
    layers: *const u32,
    count: usize,
    out: Option<&mut u32>,
) -> Error {
    guarded(|| {
        let ctx = ctx.ok_or(NULL)?;
        if layers.is_null() {
            return Err(NULL);
        }
        if count == 0 {
            return Err(INVALID);
        }
        let limit = ctx.limits.snapshot().max_size_entity_group;
        if count > 64 || (limit != 0 && count > limit as usize) {
            return Err(Failure::Limit.into());
        }
        // SAFETY: caller supplies count readable item IDs for this call.
        let ids = unsafe { slice::from_raw_parts(layers, count) };
        let mut collection = ctx.collection()?;
        let primary = collection.primary.load(Ordering::Relaxed);
        let index = ImageIndex::parse(ctx.bytes()).map_err(Failure::from)?;
        if ids.iter().any(|&id| index.item(id).is_none()) {
            return Err(Failure::NoItem.into());
        }
        let unified = ctx.settings.movie().unified;
        let group = if unified {
            let id = collection.next_id();
            // Use the same reserved holes as movie tracks. Neither a group
            // nor a track gets an infe, an iloc entry or a codec packet.
            collection.edits.reserve_track(id).map_err(Failure::from)?;
            collection.edits.add_pyramid_with_group(&index, ids, id)
        } else {
            collection.edits.add_pyramid(&index, ids)
        }
        .map_err(|e| match e {
            heif_core::ItemError::Invalid("pyramid dimensions") => {
                error(2, 2006, c"Invalid pyramid dimensions")
            }
            other => Failure::from(other).into(),
        })?;
        collection.publish(ctx, primary, primary)?;
        if unified {
            ctx.settings.notes().last = group;
        }
        if let Some(out) = out {
            *out = group;
        }
        Ok(())
    })
}

#[repr(C)]
struct Layer {
    id: u32,
    binning: u16,
    rows: u32,
    columns: u32,
}

#[unsafe(no_mangle)]
extern "C" fn heif_context_get_pyramid_entity_group_info(
    ctx: Option<&Context>,
    id: u32,
    count: Option<&mut i32>,
) -> *mut Layer {
    let mut result = ptr::null_mut();
    guarded(|| {
        let count = count.ok_or(NULL)?;
        let index = ImageIndex::parse(ctx.ok_or(NULL)?.bytes()).map_err(Failure::from)?;
        let group = index
            .pyramids()
            .map_err(Failure::from)?
            .into_iter()
            .find(|group| group.id == id)
            .ok_or(Failure::NoItem)?;
        let n = group.layers.len();
        // The release function has no count parameter. Prefix the array
        // with one private, aligned slot outside the caller-visible span.
        let mut layers = Vec::with_capacity(n + 1);
        layers.push(Layer {
            id: n as u32,
            binning: 0,
            rows: 0,
            columns: 0,
        });
        layers.extend(group.layers.iter().map(|l| Layer {
            id: l.id,
            binning: l.binning,
            rows: l.rows,
            columns: l.columns,
        }));
        *count = n as i32;
        result = Box::into_raw(layers.into_boxed_slice())
            .cast::<Layer>()
            .wrapping_add(1);
        Ok(())
    });
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_pyramid_layer_info_release(layers: *mut Layer) {
    if !layers.is_null() {
        // SAFETY: caller transfers the unmodified array pointer returned by
        // get_pyramid_entity_group_info. The private first slot stores n.
        unsafe {
            let head = layers.sub(1);
            let len = (*head).id as usize + 1;
            drop(Box::from_raw(ptr::slice_from_raw_parts_mut(head, len)));
        }
    }
}
