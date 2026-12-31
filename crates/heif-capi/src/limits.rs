// SPDX-License-Identifier: LGPL-3.0-or-later
//! Versioned C resource limits, shared by a context and its descendants.
//! The core parser's independent implementation ceilings still apply.
use crate::{Error, NULL, context::Context, decode::Info, error, guarded};
use heif_core::{Boxes, ImageIndex, ItemError};
use std::{
    cell::UnsafeCell,
    collections::BTreeMap,
    ffi::c_int,
    ptr,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

mod tables;

pub(super) const EXCEEDED: Error = error(6, 1000, c"Security limit exceeded");
const INVALID: Error = error(2, 1000, c"Security limit exceeded");

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) version: u8,
    pub(super) max_image_size_pixels: u64,
    pub(super) max_number_of_tiles: u64,
    pub(super) max_bayer_pattern_pixels: u32,
    pub(super) max_items: u32,
    pub(super) max_color_profile_size: u32,
    pub(super) max_memory_block_size: u64,
    pub(super) max_components: u32,
    pub(super) max_iloc_extents_per_item: u32,
    pub(super) max_size_entity_group: u32,
    pub(super) max_children_per_box: u32,
    pub(super) max_total_memory: u64,
    pub(super) max_sample_description_box_entries: u32,
    pub(super) max_sample_group_description_box_entries: u32,
    pub(super) max_sequence_frames: u32,
    pub(super) max_number_of_file_brands: u32,
    pub(super) max_bad_pixels: u32,
    pub(super) max_iso23001_17_pixel_size_bytes: u32,
    pub(super) parent: *const Limits,
}

// SAFETY: parent is an opaque ABI field, never followed. Global tables are immutable.
unsafe impl Sync for Limits {}
// SAFETY: parent carries no ownership or thread affinity.
unsafe impl Send for Limits {}

// libheif v1.23.7, security_limits.cc.
static GLOBAL: Limits = Limits {
    version: 4,
    max_image_size_pixels: 32768 * 32768,
    max_number_of_tiles: 4096 * 4096,
    max_bayer_pattern_pixels: 256,
    max_items: 1000,
    max_color_profile_size: 100 << 20,
    max_memory_block_size: 4 << 30,
    max_components: 256,
    max_iloc_extents_per_item: 32,
    max_size_entity_group: 64,
    max_children_per_box: 100,
    max_total_memory: 4 << 30,
    max_sample_description_box_entries: 1024,
    max_sample_group_description_box_entries: 1024,
    max_sequence_frames: 18_000_000,
    max_number_of_file_brands: 1000,
    max_bad_pixels: 1000,
    max_iso23001_17_pixel_size_bytes: 256,
    parent: ptr::null(),
};
pub(crate) static DISABLED: Limits = Limits {
    version: 4,
    // SAFETY: all other fields are integers or nullable raw pointers.
    ..unsafe { std::mem::zeroed() }
};

impl Default for Limits {
    fn default() -> Self {
        GLOBAL
    }
}

/// External writes through heif_context_get_security_limits require exclusive
/// access, including against operations on all handles of this context.
pub(super) struct Budget {
    limits: UnsafeCell<Limits>,
    live: AtomicU64,
    registered: OnceLock<()>,
}

// SAFETY: concurrent C calls only read the limits. Mutations through a setter
// or the raw C pointer require exclusion by the caller. Charges are atomic.
unsafe impl Sync for Budget {}

impl Default for Budget {
    fn default() -> Self {
        let limits = match std::env::var("LIBHEIF_SECURITY_LIMITS").as_deref() {
            Ok("off" | "OFF") => DISABLED,
            _ => GLOBAL,
        };
        Self {
            limits: UnsafeCell::new(limits),
            live: AtomicU64::new(0),
            registered: OnceLock::new(),
        }
    }
}

// add_plane_safe accepts a raw limits pointer, which may also be a
// standalone caller-owned table. Only a registered context carries a
// shared total-memory account. Never cast a foreign table into a Budget.
static ACCOUNTS: Mutex<BTreeMap<usize, Weak<Budget>>> = Mutex::new(BTreeMap::new());

impl Budget {
    pub(super) fn as_limits(self: &Arc<Self>) -> *mut Limits {
        let address = self.limits.get();
        self.registered.get_or_init(|| {
            ACCOUNTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(address as usize, Arc::downgrade(self));
        });
        address
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        if self.registered.get().is_some() {
            ACCOUNTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(self.limits.get() as usize));
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_global_security_limits() -> *const Limits {
    &GLOBAL
}

#[unsafe(no_mangle)]
extern "C" fn heif_get_disabled_security_limits() -> *const Limits {
    &DISABLED
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_security_limits(ctx: *const Context) -> *mut Limits {
    // SAFETY: a non-null argument denotes a live context. Its budget has
    // a stable address, even when the document is read again.
    unsafe { ctx.as_ref() }.map_or(ptr::null_mut(), |c| c.limits.as_limits())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_set_security_limits(
    ctx: *mut Context,
    src: *const Limits,
) -> Error {
    guarded(|| {
        // SAFETY: a non-null context is exclusively available for modification.
        let dst = unsafe { heif_context_get_security_limits(ctx) };
        if src.is_null() || dst.is_null() {
            return Err(NULL);
        }
        // v1 fields also apply when the caller sets the version byte to zero.
        // Read the promised prefix only, without forming a full-size reference.
        // SAFETY: caller supplies a readable prefix and a writable context.
        let version = unsafe { (*src).version };
        let mut out = GLOBAL;
        // SAFETY: dst always refers to a full v4 allocation.
        out.version = unsafe { (*dst).version };
        macro_rules! copy {
            ($($name:ident),+ $(,)?) => {
                // SAFETY: each invocation is guarded by the source version.
                unsafe { $(out.$name = (*src).$name;)+ }
            };
        }
        copy!(
            max_image_size_pixels,
            max_number_of_tiles,
            max_bayer_pattern_pixels,
            max_items,
            max_color_profile_size,
            max_memory_block_size,
            max_components,
            max_iloc_extents_per_item,
            max_size_entity_group,
            max_children_per_box,
        );
        if version >= 2 {
            copy!(
                max_total_memory,
                max_sample_description_box_entries,
                max_sample_group_description_box_entries
            );
        }
        if version >= 3 {
            copy!(max_sequence_frames, max_number_of_file_brands);
        }
        if version >= 4 {
            copy!(max_bad_pixels, max_iso23001_17_pixel_size_bytes);
        }
        // SAFETY: all source accesses precede this write, even for self-copy.
        // Never import a caller's internal parent.
        unsafe { dst.write(out) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_set_maximum_image_size_limit(ctx: *mut Context, width: c_int) {
    // SAFETY: setter callers provide exclusive access to their context.
    let dst = unsafe { heif_context_get_security_limits(ctx) };
    if !dst.is_null() {
        // SAFETY: dst is the context-owned writable limits table.
        unsafe {
            (*dst).max_image_size_pixels = width.unsigned_abs() as u64 * width.unsigned_abs() as u64
        };
    }
}

fn exceeds(value: u64, limit: impl Into<u64>) -> bool {
    let limit = limit.into();
    limit != 0 && value > limit
}

impl Budget {
    pub(crate) fn snapshot(&self) -> Limits {
        // SAFETY: the C caller excludes mutations while using the context or its handles.
        unsafe { self.limits.get().read() }
    }

    pub(super) fn input_limit(&self) -> usize {
        let limits = self.snapshot();
        let bound = |n| if n == 0 { u64::MAX } else { n };
        let remaining =
            bound(limits.max_total_memory).saturating_sub(self.live.load(Ordering::Relaxed));
        // Recheck with an atomic reservation after materializing the ranges.
        usize::try_from(remaining.min(bound(limits.max_memory_block_size))).unwrap_or(usize::MAX)
    }

    pub(super) fn check_input(self: &Arc<Self>, data: &[u8]) -> Result<Option<Reservation>, Error> {
        let limits = self.snapshot();
        let bytes = limits.containers(data, *b"root", 0)?;
        // Match Box_mini's payload charge before expanding a minimized
        // image. The replacement file owns the sample bytes for the
        // lifetime of the document. An open-ended final box uses EOF.
        if let Some(b) = Boxes::new(data)
            .nth(1)
            .and_then(Result::ok)
            .filter(|b| b.kind == *b"mini" && data.get(8..12) == Some(b"mif3"))
        {
            let err = error(6, 1000, c"Security limit exceeded in MinimizedImageBox");
            let size = b.payload.len() as u64;
            if exceeds(size, limits.max_memory_block_size) {
                return Err(err);
            }
            return self
                .reserve(
                    bytes.checked_add(size).ok_or(err)?,
                    0,
                    limits.max_total_memory,
                )
                .map(Some)
                .map_err(|_| err);
        }
        let tables = (bytes != 0)
            .then(|| self.reserve(bytes, 0, limits.max_total_memory))
            .transpose()?;
        // The core parser always bounds each location to 32 extents.
        // Derived descriptors are read at open time, unlike coded images.
        let extents =
            (1..GLOBAL.max_iloc_extents_per_item).contains(&limits.max_iloc_extents_per_item);
        let blocks = (1..GLOBAL.max_memory_block_size).contains(&limits.max_memory_block_size);
        // A movie-only file has no item location table. Lowering its
        // single-block budget must not force a still-image parse.
        if (extents || blocks)
            && Boxes::new(data)
                .map_while(Result::ok)
                .any(|b| b.kind == *b"meta")
        {
            let index = ImageIndex::parse(data).map_err(crate::Failure::from)?;
            let mut descriptors = BTreeMap::<u32, u64>::new();
            index
                .visit_extents(|id, n, _, _, len, _, _| {
                    if extents && n > limits.max_iloc_extents_per_item as usize {
                        return Err(ItemError::Limit);
                    }
                    if blocks && matches!(index.item(id).map(|i| &i.kind), Some(b"grid" | b"iovl"))
                    {
                        let size = descriptors.entry(id).or_default();
                        *size = size.checked_add(len as u64).ok_or(ItemError::Limit)?;
                        if exceeds(*size, limits.max_memory_block_size) {
                            return Err(ItemError::Limit);
                        }
                    }
                    Ok(())
                })
                .map_err(crate::Failure::from)?;
        }
        Ok(tables)
    }
}

fn idat_length(data: &[u8]) -> usize {
    Boxes::new(data)
        .map_while(Result::ok)
        .find(|b| &b.kind == b"meta")
        .and_then(|b| b.payload.get(4..))
        .and_then(|children| {
            Boxes::new(children)
                .map_while(Result::ok)
                .find(|b| &b.kind == b"idat")
        })
        .map_or(0, |b| b.payload.len())
}

/// A decode temporarily charges its working set. Only the image planes
/// remain charged after success. An error or unwind rolls back both parts.
pub(super) struct Reservation {
    account: Arc<Budget>,
    held: u64,
    output: u64,
}

impl Reservation {
    pub(super) fn belongs_to(&self, budget: &Arc<Budget>) -> bool {
        Arc::ptr_eq(&self.account, budget)
    }

    /// Keep an expanded Exif packet charged alongside its original mini box.
    pub(super) fn add_persistent(&mut self, bytes: usize) -> Result<(), Error> {
        let total = self.account.snapshot().max_total_memory;
        let mut additional = self.account.reserve(bytes as u64, 0, total)?;
        self.held += additional.held;
        self.output += additional.output;
        additional.held = 0;
        Ok(())
    }

    pub(super) fn into_image(mut self) -> Self {
        self.account
            .live
            .fetch_sub(self.held - self.output, Ordering::Relaxed);
        self.held = self.output;
        self
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.account.live.fetch_sub(self.held, Ordering::Relaxed);
    }
}

impl Budget {
    fn reserve(
        self: &Arc<Self>,
        output: u64,
        scratch: u64,
        max: u64,
    ) -> Result<Reservation, Error> {
        let held = output.checked_add(scratch).ok_or(EXCEEDED)?;
        // Only a scalar counter is shared. No other data is published by a charge.
        let mut current = self.live.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(held)
                .filter(|&n| !exceeds(n, max))
                .ok_or(EXCEEDED)?;
            match self.live.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
        Ok(Reservation {
            account: self.clone(),
            held,
            output,
        })
    }

    pub(super) fn retain_frame(
        self: &Arc<Self>,
        mut blocks: impl Iterator<Item = Result<u64, Error>>,
    ) -> Result<Reservation, Error> {
        let limits = self.snapshot();
        let bytes = blocks.try_fold(0u64, |sum, block| {
            let bytes = block?;
            if exceeds(bytes, limits.max_memory_block_size) {
                return Err(EXCEEDED);
            }
            sum.checked_add(bytes).ok_or(EXCEEDED)
        })?;
        self.reserve(bytes, 0, limits.max_total_memory)
    }

    pub(super) fn retain(self: &Arc<Self>, bytes: usize) -> Result<Reservation, Error> {
        let limits = self.snapshot();
        if exceeds(bytes as u64, limits.max_memory_block_size) {
            return Err(EXCEEDED);
        }
        self.reserve(bytes as u64, 0, limits.max_total_memory)
    }

    #[cfg(test)]
    /// SAFETY: no concurrent access or live references to the C limits table.
    pub(crate) unsafe fn test_update(&self, modify: impl FnOnce(&mut Limits)) {
        // SAFETY: tests mutate a newly constructed, thread-local context.
        unsafe { modify(&mut *self.limits.get()) }
    }

    pub(super) fn check_tiles(&self, columns: u32, rows: u32) -> Result<(), Error> {
        if exceeds(
            u64::from(columns) * u64::from(rows),
            self.snapshot().max_number_of_tiles,
        ) {
            return Err(EXCEEDED);
        }
        Ok(())
    }

    pub(super) fn check_tile_packet(&self, item: &heif_core::PrimaryItem<'_>) -> Result<(), Error> {
        let limits = self.snapshot();
        if limits.max_image_size_pixels == 0
            || limits.max_image_size_pixels >= GLOBAL.max_image_size_pixels
        {
            return Ok(());
        }
        if limits.av1_exceeds(item)
            || (&item.kind == b"hvc1"
                && exceeds(
                    heif_heic::coded_pixels(item).map_err(crate::Failure::from)?,
                    limits.max_image_size_pixels,
                ))
        {
            return Err(EXCEEDED);
        }
        Ok(())
    }

    pub(super) fn check_pixels(&self, w: u32, h: u32) -> Result<(), Error> {
        if exceeds(
            u64::from(w) * u64::from(h),
            self.snapshot().max_image_size_pixels,
        ) {
            return Err(EXCEEDED);
        }
        Ok(())
    }

    pub(super) fn check_area(&self, info: &Info) -> Result<(), Error> {
        let limit = self.snapshot().max_image_size_pixels;
        if exceeds(
            u64::from(info.ispe_width) * u64::from(info.ispe_height),
            limit,
        ) || exceeds(u64::from(info.width) * u64::from(info.height), limit)
        {
            return Err(EXCEEDED);
        }
        Ok(())
    }

    pub(super) fn reserve_raster(
        self: &Arc<Self>,
        (w, h): (u32, u32),
        mask_bits: Option<u8>,
        alpha: bool,
    ) -> Result<Reservation, Error> {
        let limits = self.snapshot();
        let channels = if mask_bits.is_some() { 0 } else { 3 };
        let size = limits.planar(w, h, channels, i32::from(mask_bits.unwrap_or(16)), alpha)?;
        self.reserve(0, size, limits.max_total_memory)
    }

    pub(super) fn reserve_rgb_scratch(
        self: &Arc<Self>,
        w: u32,
        h: u32,
        bits: u8,
    ) -> Result<Reservation, Error> {
        let limits = self.snapshot();
        self.reserve(
            0,
            limits.planar(w, h, 3, bits.into(), false)?,
            limits.max_total_memory,
        )
    }

    pub(super) fn reserve_decode(
        self: &Arc<Self>,
        info: &Info,
        chroma: i32,
        data: &[u8],
    ) -> Result<Reservation, Error> {
        self.reserve_indexed(info, chroma, data, false)
            .map(|(r, _)| r)
    }

    // External decoders describe their actual raster through the C image
    // they return. Charge only the selected compressed inputs in advance.
    // Charging the preferred layout here would duplicate the live planes
    // and would miss extra canvases allocated during a callback.
    pub(super) fn reserve_plugin_inputs<'a>(
        self: &Arc<Self>,
        info: &Info,
        data: &'a [u8],
    ) -> Result<(Reservation, Option<ImageIndex<'a>>), Error> {
        let limits = self.snapshot();
        let (bytes, index) = limits.coded_inputs(data, info)?;
        Ok((self.reserve(0, bytes, limits.max_total_memory)?, index))
    }

    pub(super) fn reserve_indexed<'a>(
        self: &Arc<Self>,
        info: &Info,
        chroma: i32,
        data: &'a [u8],
        defer_rgb8_scratch: bool,
    ) -> Result<(Reservation, Option<ImageIndex<'a>>), Error> {
        self.check_area(info)?;
        let limits = self.snapshot();
        // Use the larger of stored and displayed allocations, including a
        // possible 90-degree rotation. The limits are logical plane budgets,
        // not an estimate of codec-private scratch space or process RSS.
        let source = limits.planar(
            info.ispe_width,
            info.ispe_height,
            info.preferred.1,
            info.luma,
            info.alpha,
        )?;
        let output = |w, h| match chroma {
            10 => limits.plane(w, h, 3),
            11 => limits.plane(w, h, 4),
            12 | 14 => limits.plane(w, h, 6),
            13 | 15 => limits.plane(w, h, 8),
            _ => limits.planar(
                w,
                h,
                if chroma == 99 {
                    info.preferred.1
                } else {
                    chroma
                },
                info.luma,
                info.alpha,
            ),
        };
        let out = output(info.width, info.height)?.max(output(info.ispe_width, info.ispe_height)?);
        let (coded, index) = limits.coded_inputs(data, info)?;
        // Account for planar RGB in the reference conversion before packing.
        // The native backend's own internal allocations remain independent.
        let intermediate = if (10..=15).contains(&chroma) && !defer_rgb8_scratch {
            limits.planar(info.width, info.height, 3, info.luma, false)?
        } else {
            0
        };
        let scratch = source
            .checked_add(coded)
            .and_then(|size| size.checked_add(intermediate))
            .ok_or(EXCEEDED)?;
        Ok((self.reserve(out, scratch, limits.max_total_memory)?, index))
    }
}

/// Compute the padded storage and charge it before allocating. A v4 derived
/// table may point back to its registered root. Treat this as a lookup key
/// only; the caller owns the table and it need not survive the call.
pub(crate) unsafe fn writable_layout(
    w: u32,
    h: u32,
    bytes: u64,
    raw: *const Limits,
) -> Result<(i32, usize, Option<Reservation>), Error> {
    let mut limits = DISABLED;
    let mut key = raw;
    if !raw.is_null() {
        // SAFETY: caller keeps the versioned prefix live. Read v1 fields
        // individually so a shorter table never requires a full v4 object.
        unsafe {
            limits.max_image_size_pixels = (*raw).max_image_size_pixels;
            limits.max_memory_block_size = (*raw).max_memory_block_size;
            if (*raw).version >= 2 {
                limits.max_total_memory = (*raw).max_total_memory;
            }
            if (*raw).version >= 4 && !(*raw).parent.is_null() {
                key = (*raw).parent;
            }
        }
    }
    let account = if key.is_null() {
        None
    } else {
        ACCOUNTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(key as usize))
            .and_then(Weak::upgrade)
    };
    if let Some(parent) = &account {
        // A plugin can tighten a derived table, but an older snapshot or
        // a disabled local limit must never raise a registered root's cap.
        let root = parent.snapshot();
        let cap = |a: u64, b: u64| if a == 0 || b == 0 { a.max(b) } else { a.min(b) };
        limits.max_image_size_pixels =
            cap(limits.max_image_size_pixels, root.max_image_size_pixels);
        limits.max_memory_block_size =
            cap(limits.max_memory_block_size, root.max_memory_block_size);
        limits.max_total_memory = cap(limits.max_total_memory, root.max_total_memory);
    }
    if exceeds(u64::from(w) * u64::from(h), limits.max_image_size_pixels) {
        return Err(EXCEEDED);
    }
    let (stride, size) = limits.plane_layout(w, h, bytes)?;
    Ok((
        i32::try_from(stride).map_err(|_| EXCEEDED)?,
        usize::try_from(size).map_err(|_| EXCEEDED)?,
        account
            .map(|a| a.reserve(size, 0, limits.max_total_memory))
            .transpose()?,
    ))
}

impl Limits {
    fn plane(&self, w: u32, h: u32, bytes: u64) -> Result<u64, Error> {
        self.plane_layout(w, h, bytes).map(|(_, size)| size)
    }

    // heif v1.23.7 pixelimage.cc budgets even dimensions, a minimum
    // 64x64 plane, aligned rows (plus one line on 512-byte multiples)
    // and 15 bytes to align the start. Decoded output stays compact.
    pub(crate) fn plane_layout(&self, w: u32, h: u32, bytes: u64) -> Result<(u64, u64), Error> {
        let round = |n: u32| u64::from(n.max(64)).next_multiple_of(2);
        let mut stride = (round(w) * bytes).next_multiple_of(16);
        if stride % 512 == 0 {
            stride += 64;
        }
        let size = stride
            .checked_mul(round(h))
            .and_then(|n| n.checked_add(15))
            .ok_or(EXCEEDED)?;
        if exceeds(size, self.max_memory_block_size) {
            return Err(EXCEEDED);
        }
        Ok((stride, size))
    }

    fn planar(&self, w: u32, h: u32, chroma: i32, bits: i32, alpha: bool) -> Result<u64, Error> {
        let bytes = if bits > 8 { 2 } else { 1 };
        let y = self.plane(w, h, bytes)?;
        let c = match chroma {
            0 => 0,
            1 => self.plane(w.div_ceil(2), h.div_ceil(2), bytes)?,
            2 => self.plane(w.div_ceil(2), h, bytes)?,
            _ => y,
        };
        y.checked_mul(if alpha { 2 } else { 1 })
            .and_then(|n| n.checked_add(c))
            .and_then(|n| n.checked_add(c))
            .ok_or(EXCEEDED)
    }

    fn av1_exceeds(&self, item: &heif_core::PrimaryItem<'_>) -> bool {
        if &item.kind != b"av01" || item.av1_operating_point.unwrap_or_default() != 0 {
            // A selected lower spatial layer can have a much smaller ispe.
            // The AV1 decoder separately bounds the selected output surface.
            return false;
        }
        let Some(obus) = item.av1_config.and_then(|c| c.get(4..)) else {
            return false;
        };
        let upper = if self.max_image_size_pixels == 0 {
            u64::MAX
        } else {
            self.max_image_size_pixels
        };
        let cap = heif_core::coded_pixel_limit((item.width, item.height), 128, upper);
        heif_core::av1::coded_pixels(obus, &item.data).is_ok_and(|area| area > cap)
    }

    // libheif checks coded dimensions before testing whether all spatial
    // layers were supplied. Preserve this error priority without rescanning
    // successful decodes or changing the native Rust API's diagnostics.
    pub(super) fn decode_failure(
        &self,
        failure: crate::Failure,
        info: &Info,
        data: &[u8],
    ) -> crate::Failure {
        if matches!(failure, crate::Failure::UnsupportedFeature)
            && info.coded
            && ImageIndex::parse(data)
                .and_then(|index| index.resolve(info.id))
                .is_ok_and(|item| self.av1_exceeds(&item))
        {
            return crate::Failure::Limit;
        }
        failure
    }

    // Check the selected item, its auxiliary alpha and all derived inputs,
    // excluding unrelated top-level images. Count repeated tile IDs once.
    fn coded_inputs<'a>(
        &self,
        data: &'a [u8],
        info: &Info,
    ) -> Result<(u64, Option<ImageIndex<'a>>), Error> {
        // For a single coded item we can reuse the budget scan for metadata
        // after decoding. Never treat a permissive C directory as a strict
        // one, or retain a second large grid directory across pixel output.
        let (index, strict) = match info.coded.then(|| ImageIndex::parse(data)) {
            Some(Ok(i)) => (i, true),
            _ => (
                ImageIndex::parse_for_libheif(data).map_err(crate::Failure::from)?,
                false,
            ),
        };
        let mut idat_size = None;
        let mut add = |size: &mut u64, method, start, n| {
            // Zero length extends to the end of the containing resource.
            let bytes = if n != 0 {
                n
            } else {
                let end = match method {
                    0 => data.len(),
                    1 => *idat_size.get_or_insert_with(|| idat_length(data)),
                    _ => return Err(ItemError::Unsupported("item construction method")),
                };
                end.checked_sub(start).ok_or(ItemError::Truncated)?
            };
            *size = size.checked_add(bytes as u64).ok_or(ItemError::Limit)?;
            Ok(())
        };
        // A standalone packet needs neither the dependency graph nor a map
        // of lengths. Still visit every extent and sum all parts of this
        // packet. Tighter application pixel limits require the full checks.
        let check_dimensions = !info.tiled
            && self.max_image_size_pixels != 0
            && self.max_image_size_pixels < GLOBAL.max_image_size_pixels;
        if !check_dimensions && info.coded && index.references().next().is_none() {
            let mut size = 0;
            index
                .visit_extents(|id, _, method, start, n, _, _| {
                    if id == info.id {
                        add(&mut size, method, start, n)?;
                    }
                    Ok(())
                })
                .map_err(crate::Failure::from)?;
            if exceeds(size, self.max_memory_block_size) {
                return Err(EXCEEDED);
            }
            let reusable = strict && index.items().len() == 1;
            return Ok((size, reusable.then_some(index)));
        }
        let selected = crate::reader::selected_inputs(&index, info.id)?;
        let mut lengths = BTreeMap::<u32, u64>::new();
        index
            .visit_extents(|id, _, method, start, n, _, _| {
                if selected.contains(&id) {
                    add(lengths.entry(id).or_default(), method, start, n)?;
                }
                Ok(())
            })
            .map_err(crate::Failure::from)?;
        let mut total = 0u64;
        for id in selected {
            let len = lengths.get(&id).copied().unwrap_or_default();
            if exceeds(len, self.max_memory_block_size) {
                return Err(EXCEEDED);
            }
            total = total.checked_add(len).ok_or(EXCEEDED)?;
            // Tiled items are checked against the selected packet, not the canvas.
            if check_dimensions {
                // ImageMagick and libvips set a tighter context limit. A
                // derived image has a canvas, not a standalone coded packet.
                // Its dimg children are checked individually by this loop.
                if index
                    .item(id)
                    .is_some_and(|item| matches!(&item.kind, b"grid" | b"iden" | b"iovl"))
                {
                    let (stored, display, _) =
                        index.directory_geometry(id).map_err(crate::Failure::from)?;
                    for (w, h) in [stored, display] {
                        if exceeds(u64::from(w) * u64::from(h), self.max_image_size_pixels) {
                            return Err(EXCEEDED);
                        }
                    }
                    continue;
                }
                let item = index.resolve(id).map_err(crate::Failure::from)?;
                let area = u64::from(item.width) * u64::from(item.height);
                if exceeds(area, self.max_image_size_pixels) || self.av1_exceeds(&item) {
                    return Err(EXCEEDED);
                }
                if &item.kind == b"hvc1" {
                    let pixels = heif_heic::coded_pixels(&item).map_err(crate::Failure::from)?;
                    if exceeds(pixels, self.max_image_size_pixels) {
                        return Err(EXCEEDED);
                    }
                }
            }
        }
        Ok((total, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_and_referenced_packet_charges_keep_all_extents_and_limits() {
        use heif_core::{SingleImage, mux_alpha};
        let rgb = SingleImage::Avif {
            config: [0x81, 0, 12, 0],
            packet: b"image",
        }
        .mux(16, 16)
        .unwrap();
        let ctx = Context::test_open(rgb.clone(), 0);
        let h = ctx.test_primary();
        assert!(h.info.coded);
        assert_eq!(ctx.primary_entry().unwrap().kind, *b"av01");
        let (bytes, index) = GLOBAL.coded_inputs(&rgb, &h.info).ok().unwrap();
        assert_eq!(bytes, 5);
        assert_eq!(index.unwrap().primary_id(), h.info.id);
        let mut limits = GLOBAL;
        limits.max_image_size_pixels = 255;
        assert!(limits.coded_inputs(&rgb, &h.info).is_err());

        // Split the packet at byte two and let the second part run to EOF.
        let mut split = rgb.clone();
        let pos = |tag: &[u8]| rgb.windows(4).position(|s| s == tag).unwrap();
        let loc = pos(b"iloc");
        for offset in [pos(b"meta") - 4, loc - 4, loc + 16] {
            let field = &mut split[offset..offset + 4];
            let n = u32::from_be_bytes(field[..].try_into().unwrap());
            field.copy_from_slice(&(n + 8).to_be_bytes());
        }
        split[loc + 20..loc + 22].copy_from_slice(&2u16.to_be_bytes());
        split[loc + 26..loc + 30].copy_from_slice(&2u32.to_be_bytes());
        split.splice(loc + 30..loc + 30, [0, 0, 0, 2, 0, 0, 0, 0]);
        let (bytes, index) = GLOBAL.coded_inputs(&split, &h.info).ok().unwrap();
        assert_eq!(bytes, 5);
        assert_eq!(index.unwrap().primary_id(), h.info.id);
        limits = GLOBAL;
        limits.max_memory_block_size = 4;
        assert!(limits.coded_inputs(&split, &h.info).is_err());
        let alpha = SingleImage::Avif {
            config: [0x81, 0, 28, 0],
            packet: b"coverage",
        }
        .mux_planar(16, 16, 8, 0)
        .unwrap();
        let pair = mux_alpha(&rgb, &alpha, false).unwrap();
        let master = Context::test_open(pair.clone(), 0).test_primary();
        let (bytes, index) = GLOBAL.coded_inputs(&pair, &master.info).ok().unwrap();
        assert_eq!(bytes, 13);
        assert!(index.is_none());
        limits.max_memory_block_size = 7;
        assert!(limits.coded_inputs(&pair, &master.info).is_err());
    }

    #[test]
    fn mini_payload_charges_both_limits_and_releases_after_use() {
        for len in [0u32, 20] {
            let mut data = b"\0\0\0\x10ftypmif3avif".to_vec();
            data.extend(len.to_be_bytes());
            data.extend(b"mini0123456789ab");
            for (block, total) in [(11, 0), (0, 11), (12, 12)] {
                let mut budget = Budget::default();
                budget.limits.get_mut().max_memory_block_size = block;
                budget.limits.get_mut().max_total_memory = total;
                let account = Arc::new(budget);
                let held = account.check_input(&data);
                assert_eq!(held.is_ok(), block == 12);
                if held.is_ok() {
                    assert_eq!(account.live.load(Ordering::Relaxed), 12);
                    assert!(account.check_input(&data).is_err());
                }
                drop(held);
                assert_eq!(account.live.load(Ordering::Relaxed), 0);
            }
        }
    }

    #[test]
    fn concurrent_reservations_and_release_use_one_account() {
        let budget = Arc::new(Budget::default());
        // Hold one decode while a second thread tries to charge the same context.
        let decoded = budget.reserve(48, 52, 100).ok().unwrap();
        std::thread::scope(|s| {
            let test = s.spawn(|| budget.reserve(1, 0, 100).is_err());
            assert!(test.join().unwrap());
        });
        let image = decoded.into_image();
        assert!(budget.reserve(53, 0, 100).is_err());
        assert!(budget.reserve(51, 1, 100).is_ok());
        assert!(budget.reserve(u64::MAX, 0, 0).is_err());
        assert!(budget.reserve(u64::MAX, 1, 0).is_err());
        drop(image);
        assert_eq!(budget.live.load(Ordering::Relaxed), 0);
        assert!(budget.reserve(95, 5, 100).is_ok());
    }

    #[test]
    fn writable_planes_share_the_decode_budget_and_release_after_context() {
        let account = Arc::new(Budget::default());
        let weak = Arc::downgrade(&account);
        let mut table = Limits {
            parent: account.as_limits(),
            max_total_memory: 64 * 64 + 15,
            ..Limits::default()
        };
        // SAFETY: table and its registered parent are live across the call.
        let (_, _, plane) = unsafe { writable_layout(5, 3, 1, &table) }.ok().unwrap();
        assert!(account.reserve(1, 0, table.max_total_memory).is_err());
        table.parent = ptr::null();
        // SAFETY: this standalone public copy owns no total-memory account.
        let (_, _, standalone) = unsafe { writable_layout(5, 3, 1, &table) }.ok().unwrap();
        assert!(standalone.is_none());
        drop(account);
        assert!(weak.upgrade().is_some());
        drop(plane);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn a_derived_table_may_only_reduce_the_context_limits() {
        let account = Arc::new(Budget::default());
        let size = 64 * 64 + 15;
        let mut copy = Limits {
            parent: account.as_limits(),
            ..DISABLED
        };
        let plane = |table: &Limits| {
            // SAFETY: both tables stay live and there is no concurrent access.
            unsafe { writable_layout(64, 64, 1, table) }
        };
        // SAFETY: the budget is confined to this test.
        unsafe {
            account.test_update(|l| {
                l.max_total_memory = size;
                l.max_memory_block_size = size;
                l.max_image_size_pixels = 4096;
            })
        };
        let held = plane(&copy).ok().unwrap();
        assert!(plane(&copy).is_err());
        drop(held);
        for i in 0..3 {
            let restrict = |l: &mut Limits| match i {
                0 => l.max_total_memory = size - 1,
                1 => l.max_memory_block_size = size - 1,
                _ => l.max_image_size_pixels = 4095,
            };
            copy = Limits {
                parent: account.as_limits(),
                ..GLOBAL
            };
            restrict(&mut copy);
            assert!(plane(&copy).is_err());
            copy = Limits {
                parent: account.as_limits(),
                ..DISABLED
            };
            // SAFETY: the budget is confined to this test.
            unsafe { account.test_update(restrict) };
            assert!(plane(&copy).is_err());
            // SAFETY: same exclusive test access.
            unsafe { account.test_update(|l| *l = GLOBAL) };
            assert!(plane(&copy).is_ok());
        }
        assert_eq!(account.live.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn aligned_plane_budgets_include_padding_and_slack() {
        let limits = Limits::default();
        assert_eq!(limits.plane(1, 1, 1).ok(), Some(64 * 64 + 15));
        assert_eq!(limits.plane(511, 65, 1).ok(), Some(576 * 66 + 15));
        assert_eq!(limits.plane(1280, 854, 3).ok(), Some(3_279_375));
        assert!(limits.plane(u32::MAX, u32::MAX, 8).is_err());
    }

    fn box_bytes(kind: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
        [&(bytes.len() as u32 + 8).to_be_bytes()[..], kind, bytes].concat()
    }

    #[test]
    fn retained_frame_blocks_are_atomic_and_reusable() {
        let mut account = Budget::default();
        account.limits.get_mut().max_memory_block_size = 512;
        account.limits.get_mut().max_total_memory = 1024;
        let account = Arc::new(account);
        let hold = account
            .retain_frame([Ok(512), Ok(128)].into_iter())
            .ok()
            .unwrap();
        assert!(hold.belongs_to(&account));
        assert!(!hold.belongs_to(&Arc::new(Budget::default())));
        for blocks in [[Ok(1), Ok(384)], [Ok(1), Ok(513)], [Ok(1), Err(EXCEEDED)]] {
            assert!(account.retain_frame(blocks.into_iter()).is_err());
            assert_eq!(account.live.load(Ordering::Relaxed), 640);
        }
        let full = account.retain_frame([Ok(384)].into_iter()).ok().unwrap();
        assert_eq!(account.live.load(Ordering::Relaxed), 1024);
        drop(hold);
        drop(full);
        assert!(account.retain_frame([Ok(513)].into_iter()).is_err());
        assert!(account.retain_frame([Ok(512), Ok(512)].into_iter()).is_ok());
        assert_eq!(account.live.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn presentation_tables_share_a_budget_across_tracks() {
        let table = box_bytes(b"stsz", b"\0\0\0\0\0\0\0\x07\0\0\0\x03");
        let track = box_bytes(b"trak", &box_bytes(b"stbl", &table));
        let movie = box_bytes(b"moov", &[&track[..], &track].concat());
        let mut account = Budget::default();
        account.limits.get_mut().max_memory_block_size = 144;
        account.limits.get_mut().max_total_memory = 384;
        let budget = Arc::new(account);
        let hold = budget.check_input(&movie).ok().unwrap();
        assert_eq!(budget.live.load(Ordering::Relaxed), 384);
        assert!(budget.check_input(&movie).is_err());
        assert_eq!(budget.live.load(Ordering::Relaxed), 384);
        drop(hold);
        assert_eq!(budget.live.load(Ordering::Relaxed), 0);
        assert!(budget.check_input(&movie).is_ok());
    }

    #[test]
    fn sequence_aux_counts_and_description_properties() {
        let limits = Limits {
            max_sequence_frames: 2,
            max_components: 2,
            ..Limits::default()
        };
        for (kind, payload) in [
            (b"saiz", &b"\0\0\0\x01stai\0\0\0\0\x09\0\0\0\x03"[..]),
            (b"saio", b"\0\0\0\0\0\0\0\x03"),
            (b"sdtp", b"\0\0\0\0abc"),
        ] {
            let err = limits
                .containers(&box_bytes(kind, payload), *b"stbl", 1)
                .unwrap_err();
            assert_eq!((err.code, err.subcode), (6, 1000));
        }
        let property = box_bytes(b"cmpd", b"\0\0\0\x03\0\x04\0\x05\0\x06");
        let entry = box_bytes(b"uncv", &[&[0; 78][..], &property].concat());
        let stsd = box_bytes(b"stsd", &[&b"\0\0\0\0\0\0\0\x01"[..], &entry].concat());
        let err = limits.containers(&stsd, *b"stbl", 1).unwrap_err();
        assert_eq!((err.code, err.subcode), (2, 1000));
    }

    #[test]
    fn metadata_and_sequence_counts_are_checked_before_decode() {
        let limits = Limits {
            max_size_entity_group: 1,
            max_color_profile_size: 2,
            max_items: 1,
            max_sequence_frames: 3,
            max_sample_description_box_entries: 1,
            max_sample_group_description_box_entries: 1,
            ..Limits::default()
        };
        for (kind, data, code) in [
            (b"stsd", &b"\0\0\0\0\0\0\0\x02"[..], 6),
            (b"sgpd", b"\0\0\0\0refs\0\0\0\x02", 6),
            (b"stsz", b"\0\0\0\0\0\0\0\0\0\0\0\x04", 6),
            (b"stts", b"\0\0\0\0\0\0\0\x01\0\0\0\x04\0\0\0\x01", 6),
            (b"ipma", b"\0\0\0\0\0\0\0\x02", 2),
            (b"colr", b"rICCabc", 2),
            (b"colr", b"profabc", 2),
        ] {
            let bytes = box_bytes(kind, data);
            let err = limits.containers(&bytes, *b"root", 0).unwrap_err();
            assert_eq!((err.code, err.subcode), (code, 1000));
            assert!(DISABLED.containers(&bytes, *b"root", 0).is_ok());
        }
        let group = box_bytes(b"altr", b"\0\0\0\0\0\0\0\x01\0\0\0\x02\0\0\0\x03\0\0\0\x04");
        let group = box_bytes(b"grpl", &group);
        let err = limits.containers(&group, *b"root", 0).unwrap_err();
        assert_eq!((err.code, err.subcode), (2, 1000));
    }
}
