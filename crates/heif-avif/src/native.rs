// SPDX-License-Identifier: LGPL-3.0-or-later
pub(super) mod owned;
pub(super) mod sequence;
use crate::{Av1Config, DecodeError, MAX_PIXELS};
use heif_core::{Nclx, PrimaryItem};
use heif_pixels::{Format, PixelError, PlaneView};
use std::ffi::{c_int, c_void};
use std::panic::{self, AssertUnwindSafe};

/// Inspect an AV1 sequence header without decoding a picture. Headers in
/// the coded item supersede the copy in the configuration record.
#[doc(hidden)]
pub fn sequence_signal(item: &PrimaryItem<'_>) -> Option<Nclx> {
    unsafe extern "C" {
        fn heif_rs_av1_signal(src: *const u8, len: usize, result: *mut u16) -> c_int;
    }
    if cfg!(target_os = "emscripten") {
        return None;
    }
    let config = item.av1_config?.get(4..)?;
    for data in [item.data.as_ref(), config] {
        if data.is_empty() {
            continue;
        }
        let mut v = [0; 4];
        // SAFETY: both slices live until the synchronous metadata parse
        // returns. The bridge writes four u16 values on success only.
        if unsafe { heif_rs_av1_signal(data.as_ptr(), data.len(), v.as_mut_ptr()) } != 0 {
            return Some(Nclx {
                primaries: v[0],
                transfer: v[1],
                matrix: v[2],
                full_range: v[3] != 0,
            });
        }
    }
    None
}

#[repr(C)]
#[derive(Default)]
pub struct Timing {
    pub ns: u64,
    pub calls: u64,
}

#[repr(C)]
struct Frame {
    planes: [*const u8; 3],
    stride: [isize; 2],
    width: c_int,
    height: c_int,
    depth: c_int,
    profile: c_int,
    spatial_id: c_int,
    layout: c_int,
    chroma_position: c_int,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    full_range: c_int,
}

unsafe extern "C" {
    fn heif_rs_still_422p12(bytes: *const u8, size: usize, width: u32, height: u32) -> c_int;
    fn heif_rs_temporal_frame(
        bytes: *const u8,
        size: usize,
        threads: c_int,
        limit: u32,
        op: u8,
        layers: *const u8,
        count: usize,
        target: usize,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
    ) -> c_int;
    fn heif_rs_frame(
        bytes: *const u8,
        size: usize,
        threads: c_int,
        limit: u32,
        operating_point: u8,
        prefix_layer: c_int,
        visit: unsafe extern "C" fn(*mut c_void, *const Frame),
        state: *mut c_void,
        timing: *mut Timing,
        target: *mut owned::Target,
    ) -> c_int;
    fn heif_rs_dav1d_api_version() -> *const std::ffi::c_char;
    fn dav1d_version() -> *const std::ffi::c_char;
}

pub(super) fn repeated_422p12_sequence(item: &PrimaryItem<'_>, obus: &[u8]) -> bool {
    if cfg!(target_os = "emscripten") {
        return false;
    }
    // Exactly one unextended sequence header OBU with a short length.
    let [0x0a, n @ 1..=127, payload @ ..] = obus else {
        return false;
    };
    if usize::from(*n) != payload.len() || !item.data.starts_with(obus) {
        return false;
    }
    // SAFETY: dav1d reads only this borrowed slice for the duration of
    // the call and stores the sequence header on the C stack.
    unsafe { heif_rs_still_422p12(obus.as_ptr(), obus.len(), item.width, item.height) != 0 }
}

/// Version of the dav1d API used to compile the bridge. This can differ
/// from the package version returned by `decoder_info`.
pub fn dav1d_api_version() -> &'static str {
    if cfg!(target_os = "emscripten") {
        return "unavailable";
    }
    // SAFETY: the C bridge returns a static NUL-terminated literal.
    unsafe { std::ffi::CStr::from_ptr(heif_rs_dav1d_api_version()) }
        .to_str()
        .unwrap_or("unknown")
}

pub fn version() -> &'static str {
    if cfg!(target_os = "emscripten") {
        return "unavailable";
    }
    // SAFETY: dav1d returns a process-lifetime, NUL-terminated version string.
    unsafe { std::ffi::CStr::from_ptr(dav1d_version()) }
        .to_str()
        .unwrap_or("unknown")
}

pub use heif_pixels::Output;

struct Request<F, T> {
    width: u32,
    height: u32,
    color: Option<Nclx>,
    expected: Av1Config,
    consume: Option<F>,
    result: std::thread::Result<Result<T, DecodeError>>,
}

pub(super) fn decode<F, T>(
    packet: &[u8],
    item: &PrimaryItem<'_>,
    expected: Av1Config,
    threads: u32,
    timing: Option<&mut Timing>,
    target: Option<&mut owned::Target>,
    consume: F,
) -> Result<T, DecodeError>
where
    F: FnOnce(Planes<'_>) -> T,
{
    if cfg!(target_os = "emscripten") {
        return Err(DecodeError::Unsupported("dav1d not linked"));
    }
    let mut state = Request::<F, T> {
        width: item.width,
        height: item.height,
        color: item.color,
        expected,
        consume: Some(consume),
        result: Ok(Err(DecodeError::Codec)),
    };
    #[cfg(feature = "bench")]
    let mut stage = Timing::default();
    #[cfg(feature = "bench")]
    let profiling = timing.is_none() && crate::stages::active();
    #[cfg(feature = "bench")]
    let timing = timing.or(profiling.then_some(&mut stage));
    let meter = timing.map_or(std::ptr::null_mut(), std::ptr::from_mut);
    // Non-default points can select a much smaller image than the sequence
    // maximum. Bound every decoded surface by the selected item's ispe.
    let op = item.av1_operating_point.unwrap_or(0);
    let limit = if op == 0 && expected.prefix_layer.is_none() {
        MAX_PIXELS
    } else {
        item.width
            .checked_mul(item.height)
            .filter(|&area| (1..=MAX_PIXELS).contains(&area))
            .ok_or(DecodeError::Limit)?
    };
    // SAFETY: the packet, state and optional timing object are live until
    // heif_rs_frame returns. It calls visit synchronously on this thread
    // and closes dav1d (including all worker threads) before returning.
    // Only the owned module constructs targets. Their disjoint writable
    // regions stay alive and unmoved until the synchronous call finishes.
    let status = unsafe {
        heif_rs_frame(
            packet.as_ptr(),
            packet.len(),
            threads as c_int,
            limit,
            op,
            expected.prefix_layer.map_or(-1, i32::from),
            visit::<F, T>,
            std::ptr::from_mut(&mut state).cast(),
            meter,
            target.map_or(std::ptr::null_mut(), std::ptr::from_mut),
        )
    };
    #[cfg(feature = "bench")]
    if profiling {
        crate::stages::codec(stage);
    }
    finish(state.result, status)
}

pub(super) fn decode_temporal<F, T>(
    packet: &[u8],
    item: &PrimaryItem<'_>,
    expected: Av1Config,
    threads: u32,
    layers: &[u8],
    target: usize,
    consume: F,
) -> Result<T, DecodeError>
where
    F: FnOnce(Planes<'_>) -> T,
{
    if cfg!(target_os = "emscripten") {
        return Err(DecodeError::Unsupported("dav1d not linked"));
    }
    let mut state = Request::<F, T> {
        width: item.width,
        height: item.height,
        color: item.color,
        expected,
        consume: Some(consume),
        result: Ok(Err(DecodeError::Codec)),
    };
    let limit = item
        .width
        .checked_mul(item.height)
        .filter(|&n| (1..=MAX_PIXELS).contains(&n))
        .ok_or(DecodeError::Limit)?;
    // SAFETY: both slices and the request live through the synchronous
    // decode and drain. C invokes the callback at most once, then closes
    // the context and all borrowed packet references before returning.
    let status = unsafe {
        heif_rs_temporal_frame(
            packet.as_ptr(),
            packet.len(),
            threads as c_int,
            limit,
            item.av1_operating_point.unwrap_or(0),
            layers.as_ptr(),
            layers.len(),
            target,
            visit::<F, T>,
            std::ptr::from_mut(&mut state).cast(),
        )
    };
    finish(state.result, status)
}

// Resume a callback panic only after releasing the picture and returning
// from C. The decoder context is closed by the caller or its Drop guard.
fn finish<T>(
    result: std::thread::Result<Result<T, DecodeError>>,
    status: c_int,
) -> Result<T, DecodeError> {
    match result {
        Err(payload) => panic::resume_unwind(payload),
        Ok(_) if status == 2 => Err(DecodeError::Unsupported("AV1 operating point")),
        Ok(_) if status > 0 => Err(DecodeError::Unsupported("AV1 picture layout")),
        Ok(_) if status < 0 => Err(DecodeError::Codec),
        Ok(result) => result,
    }
}

unsafe extern "C" fn visit<F, T>(state: *mut c_void, frame: *const Frame)
where
    F: FnOnce(Planes<'_>) -> T,
{
    // SAFETY: this is the one synchronous callback from the still or sequence bridge.
    // The frame stays live throughout the call. T is independent of
    // the lifetime of the picture, so it cannot borrow the native rows.
    let (req, f) = unsafe { (&mut *state.cast::<Request<F, T>>(), &*frame) };
    if let Some(consume) = req.consume.take() {
        // No callback state is reused after a panic. Catch both validation
        // and user code, then propagate the original payload in decode.
        req.result = panic::catch_unwind(AssertUnwindSafe(|| {
            #[cfg(feature = "bench")]
            let _pixels = crate::stages::pixels();
            checked_planes(f, req.width, req.height, req.color, req.expected).map(consume)
        }));
    }
}

// Only constructed for validated pictures in the callback. Rows exclude
// padding, which may be uninitialized. Lifetimes never extend past the visit.
pub(super) struct Planes<'a> {
    frame: &'a Frame,
    row_bytes: [usize; 2],
    rows: [usize; 2],
    color: Nclx,
    format: Format,
}

impl Planes<'_> {
    pub(super) fn view(&self) -> PlaneView<'_> {
        PlaneView::new(
            self,
            self.frame.width as u32,
            self.frame.height as u32,
            self.color,
            self.format,
        )
    }

    pub(super) fn render(&self, planar: bool) -> Result<Output, DecodeError> {
        heif_pixels::render_format(
            self,
            self.frame.width as u32,
            self.frame.height as u32,
            self.color,
            planar,
            self.format,
        )
        .map_err(DecodeError::from)
    }
}

impl From<PixelError> for DecodeError {
    fn from(error: PixelError) -> Self {
        match error {
            PixelError::Limit => Self::Limit,
            PixelError::UnsupportedMatrix => Self::Unsupported("color matrix"),
            PixelError::Layout => Self::Invalid("plane layout"),
            PixelError::OutputTooSmall { required } => Self::OutputTooSmall { required },
        }
    }
}

impl heif_pixels::Planes for Planes<'_> {
    fn row(&self, plane: usize, row: usize) -> &[u8] {
        let chroma = usize::from(plane != 0);
        assert!(row < self.rows[chroma]);
        let ptr = self.frame.planes[plane];
        let offset = row * self.frame.stride[chroma] as usize;
        // SAFETY: dav1d owns this live picture through the callback. checked_planes
        // checked the actual layout, pointers, byte strides and extent arithmetic.
        // Wide samples use the low 10 or 12 bits of a native-endian word.
        unsafe { std::slice::from_raw_parts(ptr.add(offset), self.row_bytes[chroma]) }
    }
}

// Keep the full frame validation shared by the different consumers.
fn checked_planes(
    f: &Frame,
    width: u32,
    height: u32,
    color: Option<Nclx>,
    expected: Av1Config,
) -> Result<Planes<'_>, DecodeError> {
    if f.width <= 0 || f.height <= 0 || f.width as u32 != width || f.height as u32 != height {
        return Err(DecodeError::Invalid("coded dimensions"));
    }
    let format = match (f.depth, f.layout) {
        (8, 400) => Format::I400,
        (10, 400) => Format::I400p10,
        (12, 400) => Format::I400p12,
        (8, 420) => Format::I420,
        (10, 420) => Format::I420p10,
        (12, 420) => Format::I420p12,
        (8, 422) => Format::I422,
        (10, 422) => Format::I422p10,
        (12, 422) => Format::I422p12,
        (8, 444) => Format::I444,
        (10, 444) => Format::I444p10,
        (12, 444) => Format::I444p12,
        _ => return Err(DecodeError::Unsupported("AV1 picture layout")),
    };
    if expected
        .spatial_layer
        .is_some_and(|layer| f.spatial_id != i32::from(layer))
    {
        return Err(DecodeError::Unsupported("AV1 spatial layer"));
    }
    // AV1 only signals chroma_sample_position for subsampled 4:2:0.
    if f.profile != i32::from(expected.profile)
        || format != expected.format
        || (f.layout == 420 && f.chroma_position != i32::from(expected.chroma_position))
    {
        return Err(DecodeError::Invalid("av1C and coded format"));
    }
    let (w, h) = (width as usize, height as usize);
    let bytes = format.bytes_per_sample();
    // Zero chroma rows keep row() from ever borrowing a missing plane.
    let mut row_bytes = [w * bytes, 0];
    let mut rows = [h, 0];
    if format.plane_count() > 1 {
        row_bytes[1] = w.div_ceil(format.chroma_divisor()) * bytes;
        rows[1] = h.div_ceil(format.chroma_divisor_y());
    }
    if (0..format.plane_count()).any(|plane| {
        let i = usize::from(plane != 0);
        f.planes[plane].is_null()
            || f.stride[i] < row_bytes[i] as isize
            || f.stride[i] % bytes as isize != 0
            || f.stride[i].checked_mul(rows[i] as isize).is_none()
    }) {
        return Err(DecodeError::Invalid("plane layout"));
    }
    let color = heif_pixels::source_color(
        color,
        Nclx {
            primaries: f.primaries as u16,
            transfer: f.transfer as u16,
            matrix: f.matrix as u16,
            full_range: f.full_range != 0,
        },
    );
    Ok(Planes {
        frame: f,
        row_bytes,
        rows,
        color,
        format,
    })
}
