// SPDX-License-Identifier: LGPL-3.0-or-later
use super::{
    ALLOCATION, Error, Failure, NULL,
    decode::{self, Info},
    guarded,
    limits::Budget,
    reader::{Reader, Stream},
    warnings::History,
};
use std::borrow::Cow;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};

enum Input {
    Owned(Vec<u8>),
    Stream(Stream),
    Borrowed(*const u8, usize),
}

// SAFETY: no-copy input is required to stay live and immutable, including
// across threads, until the last referencing context and handle are freed.
// Stream serializes access to the borrowed reader and its userdata.
unsafe impl Send for Input {}
// SAFETY: all accesses to the shared bytes are read-only under that contract.
unsafe impl Sync for Input {}

impl Input {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Stream(s) => s.metadata(),
            // SAFETY: construction checks null and length; see the no-copy contract.
            Self::Borrowed(p, n) => unsafe { std::slice::from_raw_parts(*p, *n) },
        }
    }
}

struct Document {
    input: Input,
    limits: Arc<Budget>,
    history: Box<[History]>,
    primary: Info,
    ids: Vec<u32>,
    // libheif caches the selected decoder per image, even across multiple
    // handles. A fresh document gets its own bindings. No C strings persist.
    bound: Box<[AtomicBool]>,
    threads: AtomicI32,
}

pub(super) struct Context {
    pub(super) limits: Arc<Budget>,
    doc: Option<Arc<Document>>,
    threads: c_int,
}

impl Context {
    fn read(&mut self, input: Input) -> Result<(), Error> {
        self.limits.check_input(input.bytes())?;
        let (primary, ids) = decode::inspect(input.bytes())?;
        self.doc = Some(Arc::new(Document {
            input,
            limits: Arc::clone(&self.limits),
            history: ids.iter().map(|_| History::default()).collect(),
            primary,
            bound: ids.iter().map(|_| AtomicBool::new(false)).collect(),
            ids,
            threads: AtomicI32::new(self.threads),
        }));
        Ok(())
    }
}

pub(super) struct Handle {
    doc: Arc<Document>,
    slot: usize,
    pub info: Info,
}

impl Handle {
    pub fn decoder_bound(&self) -> bool {
        self.doc.bound[self.slot].load(Ordering::Relaxed)
    }

    pub fn bind_decoder(&self) {
        self.doc.bound[self.slot].store(true, Ordering::Relaxed);
    }

    pub fn limits(&self) -> &Arc<Budget> {
        &self.doc.limits
    }

    pub fn history(&self) -> &History {
        &self.doc.history[self.slot]
    }

    pub fn grid_threads(&self) -> u32 {
        self.doc.threads.load(Ordering::Relaxed).clamp(0, 16) as u32
    }

    // Only the selected item's compressed ranges are needed after inspection.
    // Each reader decode owns its snapshot. Callbacks finish before the codec
    // or application progress functions run.
    pub fn decode_data(&self) -> Result<Cow<'_, [u8]>, Error> {
        match &self.doc.input {
            Input::Stream(s) => Ok(Cow::Owned(
                s.load(self.info.id, self.limits().input_limit() as u64)?,
            )),
            data => Ok(Cow::Borrowed(data.bytes())),
        }
    }

    pub fn threads(&self, codec_threads: i32) -> u32 {
        let budget = if codec_threads > 0 {
            codec_threads
        } else {
            self.doc.threads.load(Ordering::Relaxed)
        };
        budget.clamp(1, 16) as u32
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_get_preferred_decoding_colorspace(
    handle: *const Handle,
    colorspace: *mut c_int,
    chroma: *mut c_int,
) -> Error {
    guarded(|| {
        // SAFETY: caller retains a live handle until this query returns.
        let h = unsafe { handle.as_ref() }.ok_or(NULL)?;
        if colorspace.is_null() || chroma.is_null() {
            return Err(NULL);
        }
        // SAFETY: caller supplies two separate enum output slots.
        unsafe {
            colorspace.write(h.info.preferred.0);
            chroma.write(h.info.preferred.1);
        }
        Ok(())
    })
}

const DEFAULT_THREADS: c_int = 4;

#[unsafe(no_mangle)]
extern "C" fn heif_context_alloc() -> *mut Context {
    Box::into_raw(Box::new(Context {
        doc: None,
        limits: Arc::default(),
        threads: DEFAULT_THREADS,
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_free(ctx: *mut Context) {
    if !ctx.is_null() {
        // SAFETY: one release per heif_context_alloc result.
        drop(unsafe { Box::from_raw(ctx) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_set_max_decoding_threads(ctx: *mut Context, n: c_int) {
    // SAFETY: setters require a live, exclusively accessed context.
    if let Some(ctx) = unsafe { ctx.as_mut() } {
        ctx.threads = n;
        if let Some(doc) = &ctx.doc {
            doc.threads.store(n, Ordering::Relaxed);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_max_decoding_threads(ctx: *const Context) -> c_int {
    // SAFETY: a non-null context must be live throughout the call.
    unsafe { ctx.as_ref() }.map_or(DEFAULT_THREADS, |c| c.threads)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_reader(
    ctx: *mut Context,
    reader: *const Reader,
    userdata: *mut c_void,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: C grants exclusive access during the read. The caller
        // keeps callbacks and userdata valid for the document's lifetime.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        let limit = ctx.limits.input_limit() as u64;
        // SAFETY: reader is null or readable through its versioned prefix.
        let stream = unsafe { Stream::open(reader, userdata, limit) }?;
        ctx.read(Input::Stream(stream))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_file(
    ctx: *mut Context,
    path: *const c_char,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: mutation requires exclusive access to the caller's context.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if path.is_null() {
            return Err(NULL);
        }
        // SAFETY: path is a live, NUL-terminated filename during this call.
        let path = unsafe { CStr::from_ptr(path) };
        #[cfg(unix)]
        let path = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path.to_bytes());
        #[cfg(not(unix))]
        let path = path
            .to_str()
            .map_err(|_| super::error(1, 0, c"Invalid path"))?;
        let data =
            std::fs::read(path).map_err(|_| super::error(1, 0, c"Cannot read input file"))?;
        ctx.read(Input::Owned(data))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_memory(
    ctx: *mut Context,
    data: *const c_void,
    size: usize,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: the input range does not alias the exclusively borrowed context.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if data.is_null() {
            return Err(NULL);
        }
        if size > isize::MAX as usize {
            return Err(ALLOCATION);
        }
        // SAFETY: the caller supplies size readable bytes for this call.
        let src = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
        let mut copy = Vec::new();
        copy.try_reserve_exact(size).map_err(|_| ALLOCATION)?;
        copy.extend_from_slice(src);
        ctx.read(Input::Owned(copy))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_read_from_memory_without_copy(
    ctx: *mut Context,
    data: *const c_void,
    size: usize,
    _options: *const c_void,
) -> Error {
    guarded(|| {
        // SAFETY: the caller retains the separate immutable array for the document lifetime.
        let ctx = unsafe { ctx.as_mut() }.ok_or(NULL)?;
        if data.is_null() {
            return Err(NULL);
        }
        if size > isize::MAX as usize {
            return Err(ALLOCATION);
        }
        ctx.read(Input::Borrowed(data.cast(), size))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_number_of_top_level_images(ctx: *mut Context) -> c_int {
    // SAFETY: shared query on a live context.
    unsafe { ctx.as_ref() }
        .and_then(|c| c.doc.as_ref())
        .map_or(0, |d| d.ids.len() as c_int)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_is_top_level_image_ID(ctx: *mut Context, id: u32) -> c_int {
    // SAFETY: shared query on a live context.
    i32::from(
        unsafe { ctx.as_ref() }
            .and_then(|c| c.doc.as_ref())
            .is_some_and(|d| d.ids.contains(&id)),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_list_of_top_level_image_IDs(
    ctx: *mut Context,
    ids: *mut u32,
    count: c_int,
) -> c_int {
    if ids.is_null() || count <= 0 {
        return 0;
    }
    // SAFETY: shared query on a live context.
    let Some(doc) = unsafe { ctx.as_ref() }.and_then(|c| c.doc.as_ref()) else {
        return 0;
    };
    let n = doc.ids.len().min(count as usize);
    // SAFETY: caller owns the count-element output array, separate from internal storage.
    unsafe {
        ptr::copy_nonoverlapping(doc.ids.as_ptr(), ids, n);
    }
    n as c_int
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_primary_image_ID(ctx: *mut Context, id: *mut u32) -> Error {
    guarded(|| {
        if id.is_null() {
            return Err(NULL);
        }
        // SAFETY: live context and separate writable output slot.
        let ctx = unsafe { ctx.as_ref() }.ok_or(NULL)?;
        let doc = ctx.doc.as_ref().ok_or(Failure::NoPrimary)?;
        // SAFETY: id points to a caller-provided heif_item_id.
        unsafe { id.write(doc.primary.id) };
        Ok(())
    })
}

unsafe fn acquire(ctx: *mut Context, id: Option<u32>, out: *mut *mut Handle) -> Error {
    guarded(|| {
        if out.is_null() {
            return Err(NULL);
        }
        // SAFETY: C caller supplies a distinct writable pointer slot and live context.
        unsafe { out.write(ptr::null_mut()) };
        // SAFETY: queries use only shared context access.
        let ctx = unsafe { ctx.as_ref() }.ok_or(NULL)?;
        let doc = ctx.doc.as_ref().ok_or(if id.is_some() {
            Failure::NoItem
        } else {
            Failure::NoPrimary
        })?;
        let info = match id {
            Some(id) if id != doc.primary.id => decode::inspect_id(doc.input.bytes(), id)?,
            _ => doc.primary.clone(),
        };
        let handle = Box::new(Handle {
            slot: doc
                .ids
                .iter()
                .position(|&id| id == info.id)
                .ok_or(Failure::NoItem)?,
            doc: Arc::clone(doc),
            info,
        });
        // SAFETY: publish the initialized handle only on success.
        unsafe { out.write(Box::into_raw(handle)) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_image_handle(
    ctx: *mut Context,
    id: u32,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: same pointer contract as acquire.
    unsafe { acquire(ctx, Some(id), out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_get_primary_image_handle(
    ctx: *mut Context,
    out: *mut *mut Handle,
) -> Error {
    // SAFETY: same pointer contract as acquire.
    unsafe { acquire(ctx, None, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_image_handle_release(handle: *const Handle) {
    if !handle.is_null() {
        // SAFETY: release a handle from acquire exactly once.
        drop(unsafe { Box::from_raw(handle.cast_mut()) });
    }
}

macro_rules! query {
    ($name:ident, $ty:ty, $h:ident, $expr:expr) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(handle: *const Handle) -> $ty {
            // SAFETY: shared query while the caller retains a live handle.
            unsafe { handle.as_ref() }.map_or(0, |$h| $expr)
        }
    };
}
query!(heif_image_handle_get_item_id, u32, h, h.info.id);
query!(
    heif_image_handle_is_primary_image,
    c_int,
    h,
    i32::from(h.info.id == h.doc.primary.id)
);
query!(heif_image_handle_get_width, c_int, h, h.info.width as c_int);
query!(
    heif_image_handle_get_height,
    c_int,
    h,
    h.info.height as c_int
);
query!(
    heif_image_handle_get_ispe_width,
    c_int,
    h,
    h.info.ispe_width as c_int
);
query!(
    heif_image_handle_get_ispe_height,
    c_int,
    h,
    h.info.ispe_height as c_int
);
query!(
    heif_image_handle_has_alpha_channel,
    c_int,
    h,
    i32::from(h.info.alpha)
);
query!(
    heif_image_handle_is_premultiplied_alpha,
    c_int,
    h,
    i32::from(h.info.premultiplied)
);
query!(
    heif_image_handle_get_luma_bits_per_pixel,
    c_int,
    h,
    h.info.luma
);
query!(
    heif_image_handle_get_chroma_bits_per_pixel,
    c_int,
    h,
    h.info.chroma
);
